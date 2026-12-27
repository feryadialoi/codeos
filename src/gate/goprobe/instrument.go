//go:build ignore

// instrument wraps the functions of a Go project so that every call is recorded
// by the runtime package in runtime.go. It edits a disposable worktree in place.
//
//	go run instrument.go -root <worktree> -files a.go,b/c.go [-funcs name,Recv.name] [-gen] [-runtime runtime.go]
//
// -files @list reads the files from a list, one per line. For every wrapped
// function `Name` the declaration is renamed to `Name__gate` without moving a
// line, and a wrapper called `Name` is appended to the same file. The runtime
// is written to <module root>/zz_gateprobe/. JSON goes to stdout:
//
//	{"wrapped":[{"fn","file","start","end"}],"skipped":[{"fn","file","reason"}]}
//
// A function that is wrapped but gets no generated inputs is also in "skipped",
// with a reason that starts with "gen-skipped: ".
package main

import (
	"bytes"
	"encoding/json"
	"flag"
	"fmt"
	"go/ast"
	"go/build"
	"go/parser"
	"go/token"
	"hash/fnv"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strconv"
	"strings"
)

const (
	probeDir   = "zz_gateprobe"
	probeAlias = "zzgp"
	suffix     = "__gate"
)

type wrapped struct {
	Fn    string `json:"fn"`
	File  string `json:"file"`
	Start int    `json:"start"`
	End   int    `json:"end"`
}

type skipped struct {
	Fn     string `json:"fn"`
	File   string `json:"file"`
	Reason string `json:"reason"`
}

type report struct {
	Wrapped []wrapped `json:"wrapped"`
	Skipped []skipped `json:"skipped"`
}

func main() {
	root := flag.String("root", "", "disposable worktree")
	files := flag.String("files", "", "files relative to root, comma separated, or @file with one per line")
	funcs := flag.String("funcs", "", "only these functions: Name, Recv.Name or file.go::Recv.Name")
	gen := flag.Bool("gen", false, "let the wrappers make generated calls (also needs GATE_GEN at run time)")
	tests := flag.Bool("tests", false, "mark the tests, so that a record has the name of the test that made the call")
	also := flag.String("also", "", "another folder the tests see the worktree in")
	rt := flag.String("runtime", "", "path of runtime.go, by default next to this file")
	flag.Parse()
	if *root == "" || *files == "" {
		fatal("usage: instrument -root <worktree> -files a.go,b/c.go [-funcs name,name] [-gen]")
	}
	abs, err := filepath.Abs(*root)
	check(err)
	if *rt == "" {
		_, self, _, _ := runtime.Caller(0)
		*rt = filepath.Join(filepath.Dir(self), "runtime.go")
	}
	probe, err := os.ReadFile(*rt)
	check(err)
	probe = bytes.Replace(probe, []byte("//go:build ignore\n\n"), nil, 1)
	roots := []string{abs}
	if *also != "" {
		roots = append(roots, *also)
	}
	if real, err := filepath.EvalSymlinks(abs); err == nil && real != abs {
		roots = append(roots, real)
	}
	probe = bytes.Replace(probe, []byte("var worktreeRoots []string"),
		[]byte(fmt.Sprintf("var worktreeRoots = %#v", roots)), 1)

	list := strings.Split(*files, ",")
	if strings.HasPrefix(*files, "@") {
		data, err := os.ReadFile((*files)[1:])
		check(err)
		list = strings.Split(string(data), "\n")
	}
	names := []string{}
	for _, f := range list {
		if f = strings.TrimSpace(f); strings.HasSuffix(f, ".go") {
			names = append(names, path.Base(f))
		}
	}
	if len(names) <= 50 { // a change; with the whole project no line moves between the runs
		probe = bytes.Replace(probe, []byte("var sourceFiles []string"),
			[]byte(fmt.Sprintf("var sourceFiles = %#v", names)), 1)
	}
	want := map[string]bool{}
	for _, f := range strings.Split(*funcs, ",") {
		if f = strings.TrimSpace(f); f != "" {
			want[f] = true
		}
	}

	in := &instrumenter{root: abs, gen: *gen, want: want, pkgs: map[string]*pkgInfo{}, mods: map[string]*module{}}
	in.rep.Wrapped, in.rep.Skipped = []wrapped{}, []skipped{}
	seen := map[string]bool{}
	out := map[string][]byte{}
	usedMods := map[string]*module{}
	for _, f := range list {
		f = strings.TrimSpace(f)
		if f == "" {
			continue
		}
		f = filepath.ToSlash(filepath.Clean(f))
		if seen[f] {
			continue
		}
		seen[f] = true
		if filepath.IsAbs(f) || f == ".." || strings.HasPrefix(f, "../") {
			in.skip("", f, "outside the worktree")
			continue
		}
		text, mod := in.file(f)
		if text != nil {
			out[f] = text
		}
		if mod != nil {
			usedMods[mod.dir] = mod
		}
	}
	if *tests {
		for _, mod := range usedMods {
			in.tests(mod, out)
		}
	}
	// Everything is computed from the original tree; only now is it changed.
	for f, text := range out {
		check(os.WriteFile(filepath.Join(abs, f), text, 0o644))
	}
	for dir := range usedMods {
		d := filepath.Join(dir, probeDir)
		check(os.MkdirAll(d, 0o755))
		check(os.WriteFile(filepath.Join(d, probeDir+".go"), probe, 0o644))
	}
	enc := json.NewEncoder(os.Stdout)
	enc.SetEscapeHTML(false)
	check(enc.Encode(in.rep))
}

func fatal(msg string) {
	fmt.Fprintln(os.Stderr, msg)
	os.Exit(2)
}

func check(err error) {
	if err != nil {
		fatal("instrument: " + err.Error())
	}
}

type module struct{ dir, path string }

type instrumenter struct {
	root string
	gen  bool
	want map[string]bool
	rep  report
	pkgs map[string]*pkgInfo
	mods map[string]*module
}

func (in *instrumenter) skip(fn, file, reason string) {
	in.rep.Skipped = append(in.rep.Skipped, skipped{fn, file, reason})
}

var buildCtx = func() build.Context {
	c := build.Default
	c.GOOS, c.GOARCH, c.CgoEnabled = "linux", "amd64", true
	return c
}()

var linkname = regexp.MustCompile(`(?m)^//go:linkname[ \t]+(\S+)`)

func (in *instrumenter) file(rel string) ([]byte, *module) {
	switch {
	case !strings.HasSuffix(rel, ".go"):
		in.skip("", rel, "not a Go file")
		return nil, nil
	case strings.HasSuffix(rel, "_test.go"):
		in.skip("", rel, "test file")
		return nil, nil
	}
	for _, part := range strings.Split(path.Dir(rel), "/") {
		if part == "testdata" || part == "vendor" || part == probeDir || (part != "." && strings.HasPrefix(part, ".")) || strings.HasPrefix(part, "_") {
			in.skip("", rel, "directory "+part+" is not part of the build")
			return nil, nil
		}
	}
	abs := filepath.Join(in.root, rel)
	src, err := os.ReadFile(abs)
	if err != nil {
		in.skip("", rel, "cannot be read")
		return nil, nil
	}
	if ok, err := buildCtx.MatchFile(filepath.Dir(abs), filepath.Base(abs)); err != nil || !ok {
		in.skip("", rel, "build constraints exclude linux/amd64")
		return nil, nil
	}
	if bytes.Contains(src, []byte(probeDir)) {
		// Its module may have got more tests since.
		in.skip("", rel, "already instrumented")
		return nil, in.module(filepath.Dir(abs))
	}
	fset := token.NewFileSet()
	f, err := parser.ParseFile(fset, abs, src, parser.ParseComments|parser.SkipObjectResolution)
	if err != nil {
		in.skip("", rel, "does not parse: "+err.Error())
		return nil, nil
	}
	imports := importNames(f)
	for _, p := range imports {
		if p == "C" {
			in.skip("", rel, "cgo file")
			return nil, nil
		}
	}
	mod := in.module(filepath.Dir(abs))
	if mod == nil {
		in.skip("", rel, "no go.mod above it")
		return nil, nil
	}
	pkg := in.pkg(filepath.Dir(abs))
	fileBan := ""
	for _, imp := range f.Imports {
		p, _ := strconv.Unquote(imp.Path.Value)
		if bannedImport(p) {
			fileBan = p
			break
		}
	}
	linked := map[string]bool{}
	for _, m := range linkname.FindAllSubmatch(src, -1) {
		linked[string(m[1])] = true
	}

	h := fnv.New32a()
	h.Write([]byte(rel))
	tag := fmt.Sprintf("%08x", h.Sum32())
	off := func(p token.Pos) int { return fset.PositionFor(p, false).Offset }
	line := func(p token.Pos) int { return fset.PositionFor(p, false).Line }
	text := func(n ast.Node) string { return string(src[off(n.Pos()):off(n.End())]) }

	type insert struct {
		at   int
		text string
	}
	var edits []insert
	var tail strings.Builder
	n := 0
	for _, d := range f.Decls {
		fd, ok := d.(*ast.FuncDecl)
		if !ok {
			continue
		}
		name := fd.Name.Name
		qual := name
		if fd.Recv != nil && len(fd.Recv.List) == 1 {
			qual = recvName(fd.Recv.List[0].Type) + "." + name
		}
		fn := rel + "::" + qual
		if len(in.want) > 0 && !in.want[name] && !in.want[qual] && !in.want[fn] {
			continue
		}
		if why := unwrappable(fd, imports, linked, pkg, f.Name.Name); why != "" {
			in.skip(fn, rel, why)
			continue
		}
		in.rep.Wrapped = append(in.rep.Wrapped, wrapped{fn, rel, line(fd.Pos()), line(fd.End())})
		genOK := false
		if in.gen {
			why := in.genBan(fd, pkg, fileBan)
			if why == "" {
				genOK = true
			} else {
				in.skip(fn, rel, "gen-skipped: "+why)
			}
		}
		edits = append(edits, insert{off(fd.Name.End()), suffix})
		tail.WriteString(wrapper(fd, text, src, off, fn, fmt.Sprintf("zzgf_%s_%d", tag, n), genOK))
		n++
	}
	if n == 0 {
		return nil, nil
	}
	// On the line of the package clause, so that no line moves.
	edits = append(edits, insert{off(f.Name.End()), "; import " + probeAlias + " " + strconv.Quote(path.Join(mod.path, probeDir))})
	sort.Slice(edits, func(i, j int) bool { return edits[i].at < edits[j].at })
	var out bytes.Buffer
	last := 0
	for _, e := range edits {
		out.Write(src[last:e.at])
		out.WriteString(e.text)
		last = e.at
	}
	out.Write(src[last:])
	out.WriteString("\n")
	out.WriteString(tail.String())
	return out.Bytes(), mod
}

func recvName(t ast.Expr) string {
	for {
		switch x := t.(type) {
		case *ast.StarExpr:
			t = x.X
		case *ast.ParenExpr:
			t = x.X
		case *ast.IndexExpr:
			t = x.X
		case *ast.IndexListExpr:
			t = x.X
		case *ast.Ident:
			return x.Name
		default:
			return "?"
		}
	}
}

// unwrappable says why a declaration cannot be wrapped, or "".
func unwrappable(fd *ast.FuncDecl, imports map[string]string, linked map[string]bool, pkg *pkgInfo, pkgName string) string {
	name := fd.Name.Name
	switch {
	case fd.Body == nil:
		return "no body"
	case name == "_":
		return "blank name"
	case fd.Recv == nil && name == "init":
		return "init"
	case fd.Recv == nil && name == "main" && pkgName == "main":
		return "main"
	case fd.Recv == nil && linked[name]:
		return "go:linkname"
	case pkg.asm[name]:
		return "named in an assembly file"
	case pkg.names[name+suffix]:
		return "the name " + name + suffix + " is taken"
	}
	if fd.Doc != nil {
		for _, c := range fd.Doc.List {
			for _, dir := range []string{"//go:linkname", "//go:noescape", "//export ", "//go:nosplit", "//go:systemstack", "//go:norace"} {
				if strings.HasPrefix(c.Text, dir) {
					return strings.TrimSpace(strings.TrimPrefix(dir, "//"))
				}
			}
		}
	}
	why := ""
	ast.Inspect(fd.Body, func(n ast.Node) bool {
		switch x := n.(type) {
		case *ast.FuncLit:
			return false // recover and caller depth inside a closure do not count this frame directly
		case *ast.CallExpr:
			if id, ok := x.Fun.(*ast.Ident); ok && id.Name == "recover" && len(x.Args) == 0 {
				why = "calls recover, which only works directly in a deferred function"
			}
			if s, ok := x.Fun.(*ast.SelectorExpr); ok {
				if id, ok := s.X.(*ast.Ident); ok && imports[id.Name] == "runtime" && (s.Sel.Name == "Caller" || s.Sel.Name == "Callers") {
					why = "counts stack frames with runtime." + s.Sel.Name
				}
			}
		}
		return true
	})
	return why
}

// wrapper renders the replacement declaration. Types are copied as source text:
// they are resolved in the file scope, exactly as in the original signature.
func wrapper(fd *ast.FuncDecl, text func(ast.Node) string, src []byte, off func(token.Pos) int, fn, state string, gen bool) string {
	var modes, flags strings.Builder
	var params, args, passed, results, outs []string
	recv, call, value := "", fd.Name.Name+suffix, fd.Name.Name+suffix
	if fd.Recv != nil {
		t := fd.Recv.List[0].Type
		rt := recvText(t, src, off)
		recv = "(zzg_r " + rt + ") "
		call = "zzg_r." + call
		value = "(" + rt + ")." + value
		passed = append(passed, "zzg_r")
		modes.WriteByte('.')
		flags.WriteByte('r')
	}
	tparams := ""
	if tp := fd.Type.TypeParams; tp != nil {
		var decl, use []string
		for _, f := range tp.List {
			for _, id := range f.Names {
				nm := id.Name
				if nm == "_" {
					nm = fmt.Sprintf("zzg_T%d", len(use))
				}
				use = append(use, nm)
				decl = append(decl, nm+" "+text(f.Type))
			}
		}
		tparams = "[" + strings.Join(decl, ", ") + "]"
		call += "[" + strings.Join(use, ", ") + "]"
		value += "[" + strings.Join(use, ", ") + "]"
	}
	each := func(fl *ast.FieldList, do func(t ast.Expr)) {
		if fl == nil {
			return
		}
		for _, f := range fl.List {
			k := len(f.Names)
			if k == 0 {
				k = 1
			}
			for ; k > 0; k-- {
				do(f.Type)
			}
		}
	}
	each(fd.Type.Params, func(t ast.Expr) {
		nm := fmt.Sprintf("zzg_a%d", len(params))
		params = append(params, nm+" "+text(t))
		passed = append(passed, nm)
		if _, ok := t.(*ast.Ellipsis); ok {
			nm += "..."
			flags.WriteByte('v')
		}
		args = append(args, nm)
		modes.WriteByte(mode(t))
	})
	each(fd.Type.Results, func(t ast.Expr) {
		nm := fmt.Sprintf("zzg_o%d", len(results))
		results = append(results, nm+" "+text(t))
		outs = append(outs, nm)
	})
	if gen {
		flags.WriteByte('g')
	}
	call += "(" + strings.Join(args, ", ") + ")"
	res, assign := "", ""
	fast := call + "; return"
	if len(results) > 0 {
		res = " (" + strings.Join(results, ", ") + ")"
		assign = strings.Join(outs, ", ") + " = "
		fast = "return " + call
	}
	var b strings.Builder
	fmt.Fprintf(&b, "\nvar %s = %s.New(%q, %q, %q)\n\n", state, probeAlias, fn, flags.String(), modes.String())
	fmt.Fprintf(&b, "func %s%s%s(%s)%s {\n", recv, fd.Name.Name, tparams, strings.Join(params, ", "), res)
	fmt.Fprintf(&b, "\tzzg_c := %s.Enter()\n\tif zzg_c == nil { %s }\n", state, fast)
	fmt.Fprintf(&b, "\tdefer zzg_c.Exit()\n\tzzg_c.In(%s)\n", strings.Join(passed, ", "))
	fmt.Fprintf(&b, "\t%s%s\n\tzzg_c.Done(%s)\n", assign, call, strings.Join(outs, ", "))
	if gen {
		fmt.Fprintf(&b, "\tzzg_c.Gen(%s)\n", value)
	}
	b.WriteString("\treturn\n}\n")
	return b.String()
}

// recvText is the receiver type with blank type parameters given a name, so
// that the wrapper can write the method expression.
func recvText(t ast.Expr, src []byte, off func(token.Pos) int) string {
	var blanks []int
	ast.Inspect(t, func(n ast.Node) bool {
		if id, ok := n.(*ast.Ident); ok && id.Name == "_" {
			blanks = append(blanks, off(id.Pos()))
		}
		return true
	})
	out, last := "", off(t.Pos())
	for i, at := range blanks {
		out += string(src[last:at]) + fmt.Sprintf("zzg_T%d", i)
		last = at + 1
	}
	return out + string(src[last:off(t.End())])
}

// mode tells the runtime about the static type, which it cannot see:
// 'r' a reader, 't' render by type name only, '.' anything else.
func mode(t ast.Expr) byte {
	if s, ok := t.(*ast.StarExpr); ok {
		t = s.X
	}
	s, ok := t.(*ast.SelectorExpr)
	if !ok {
		return '.'
	}
	id, ok := s.X.(*ast.Ident)
	if !ok {
		return '.'
	}
	switch id.Name {
	case "io":
		if strings.HasPrefix(s.Sel.Name, "Read") || strings.HasSuffix(s.Sel.Name, "Reader") {
			return 'r'
		}
		return 't'
	case "context", "testing":
		return 't'
	}
	return '.'
}

var testName = regexp.MustCompile(`^(Test|Example|Fuzz)([^\p{Ll}]|$)`)

// tests puts the name of each test function of a module in front of its first
// statement. No line moves, and a file that does not parse stays as it is.
func (in *instrumenter) tests(mod *module, out map[string][]byte) {
	filepath.Walk(mod.dir, func(p string, i os.FileInfo, err error) error {
		if err != nil {
			return nil
		}
		name := i.Name()
		if i.IsDir() {
			if p != mod.dir && (name == "testdata" || name == "vendor" || strings.HasPrefix(name, ".") || strings.HasPrefix(name, "_") || in.module(p) != mod) {
				return filepath.SkipDir
			}
			return nil
		}
		if !i.Mode().IsRegular() || !strings.HasSuffix(name, "_test.go") {
			return nil
		}
		src, err := os.ReadFile(p)
		if err != nil || bytes.Contains(src, []byte(probeDir)) {
			return nil
		}
		fset := token.NewFileSet()
		f, err := parser.ParseFile(fset, p, src, parser.SkipObjectResolution)
		if err != nil {
			return nil
		}
		off := func(p token.Pos) int { return fset.PositionFor(p, false).Offset }
		rel, _ := filepath.Rel(mod.dir, filepath.Dir(p))
		var b bytes.Buffer
		last := 0
		for _, d := range f.Decls {
			fd, ok := d.(*ast.FuncDecl)
			if !ok || fd.Recv != nil || fd.Body == nil || len(fd.Body.List) == 0 || fd.Name.Name == "TestMain" || !testName.MatchString(fd.Name.Name) {
				continue
			}
			if last == 0 {
				last = off(f.Name.End())
				b.Write(src[:last])
				b.WriteString("; import " + probeAlias + " " + strconv.Quote(path.Join(mod.path, probeDir)))
			}
			at := off(fd.Body.List[0].Pos())
			b.Write(src[last:at])
			fmt.Fprintf(&b, "%s.Test(%q); ", probeAlias, path.Join(mod.path, filepath.ToSlash(rel))+"."+fd.Name.Name)
			last = at
		}
		if last > 0 {
			b.Write(src[last:])
			// Still used when a test is taken out.
			b.WriteString("\nvar _ = " + probeAlias + ".Test\n")
			file, _ := filepath.Rel(in.root, p)
			out[filepath.ToSlash(file)] = b.Bytes()
		}
		return nil
	})
}

// --- module and package facts ---

func (in *instrumenter) module(dir string) *module {
	if m, ok := in.mods[dir]; ok {
		return m
	}
	var m *module
	if data, err := os.ReadFile(filepath.Join(dir, "go.mod")); err == nil {
		if p := modulePath(string(data)); p != "" {
			m = &module{dir, p}
		}
	} else if dir != in.root && len(dir) > len(in.root) {
		m = in.module(filepath.Dir(dir))
	}
	in.mods[dir] = m
	return m
}

func modulePath(gomod string) string {
	for _, l := range strings.Split(gomod, "\n") {
		if i := strings.Index(l, "//"); i >= 0 {
			l = l[:i]
		}
		f := strings.Fields(l)
		if len(f) == 2 && f[0] == "module" {
			if s, err := strconv.Unquote(f[1]); err == nil {
				return s
			}
			return f[1]
		}
	}
	return ""
}

// pkgInfo holds what the non-test files of one directory declare and reach.
type pkgInfo struct {
	dir   string
	names map[string]bool    // every declared function and method name
	asm   map[string]bool    // names that an assembly file mentions
	nodes map[string]*fnNode // by "Name" for functions and ".Name" for methods (merged over receivers)
}

type fnNode struct {
	risk    string   // the first risky thing the body does itself
	calls   []string // keys of nodes: "<dir>\x00<key>"
	state   int      // 0 not visited, 1 in progress, 2 done
	verdict string
}

var asmName = regexp.MustCompile(`·([\pL_][\pL\pN_]*)`)

func (in *instrumenter) pkg(dir string) *pkgInfo {
	if p, ok := in.pkgs[dir]; ok {
		return p
	}
	p := &pkgInfo{dir: dir, names: map[string]bool{}, asm: map[string]bool{}, nodes: map[string]*fnNode{}}
	in.pkgs[dir] = p
	ents, err := os.ReadDir(dir)
	if err != nil {
		return p
	}
	type unit struct {
		f       *ast.File
		imports map[string]string
	}
	var units []unit
	for _, e := range ents {
		nm := e.Name()
		full := filepath.Join(dir, nm)
		if strings.HasSuffix(nm, ".s") {
			if data, err := os.ReadFile(full); err == nil {
				for _, m := range asmName.FindAllSubmatch(data, -1) {
					p.asm[string(m[1])] = true
				}
			}
			continue
		}
		if !strings.HasSuffix(nm, ".go") {
			continue
		}
		if ok, err := buildCtx.MatchFile(dir, nm); err != nil || !ok {
			continue
		}
		f, err := parser.ParseFile(token.NewFileSet(), full, nil, parser.SkipObjectResolution)
		if err != nil {
			continue
		}
		for _, d := range f.Decls {
			if fd, ok := d.(*ast.FuncDecl); ok {
				p.names[fd.Name.Name] = true
			}
		}
		if !strings.HasSuffix(nm, "_test.go") {
			units = append(units, unit{f, importNames(f)})
		}
	}
	if !in.gen {
		return p
	}
	for _, u := range units {
		for _, d := range u.f.Decls {
			if fd, ok := d.(*ast.FuncDecl); ok {
				k := nodeKey(fd)
				if p.nodes[k] == nil {
					p.nodes[k] = &fnNode{}
				}
			}
		}
	}
	mod := in.module(dir)
	for _, u := range units {
		for _, d := range u.f.Decls {
			fd, ok := d.(*ast.FuncDecl)
			if !ok || fd.Body == nil {
				continue
			}
			n := p.nodes[nodeKey(fd)]
			risk := func(s string) {
				if n.risk == "" {
					n.risk = s
				}
			}
			call := func(d, k string) { n.calls = append(n.calls, d+"\x00"+k) }
			var visit func(node ast.Node) bool
			visit = func(node ast.Node) bool {
				switch x := node.(type) {
				case *ast.GoStmt:
					risk("starts a goroutine")
				case *ast.Ident:
					if p.nodes[x.Name] != nil {
						call(dir, x.Name)
					}
				case *ast.SelectorExpr:
					if id, ok := x.X.(*ast.Ident); ok {
						if imp, ok := u.imports[id.Name]; ok {
							if riskyCall(imp, x.Sel.Name) {
								risk("uses " + imp + "." + x.Sel.Name)
							} else if mod != nil && (imp == mod.path || strings.HasPrefix(imp, mod.path+"/")) {
								call(filepath.Join(mod.dir, strings.TrimPrefix(imp, mod.path)), x.Sel.Name)
							}
							return false
						}
					}
					if strings.HasPrefix(x.Sel.Name, "ListenAndServe") {
						risk("calls " + x.Sel.Name)
					}
					if p.nodes["."+x.Sel.Name] != nil {
						call(dir, "."+x.Sel.Name)
					}
					ast.Inspect(x.X, visit) // not x.Sel, which is no plain name
					return false
				}
				return true
			}
			ast.Inspect(fd.Body, visit)
		}
	}
	return p
}

func nodeKey(fd *ast.FuncDecl) string {
	if fd.Recv != nil {
		return "." + fd.Name.Name
	}
	return fd.Name.Name
}

// reach follows calls by name, inside the module, to something risky.
func (in *instrumenter) reach(dir, key string) string {
	n := in.pkg(dir).nodes[key]
	if n == nil || n.state == 1 {
		return ""
	}
	if n.state == 2 {
		return n.verdict
	}
	n.state = 1
	n.verdict = n.risk
	if n.verdict == "" {
		for _, c := range n.calls {
			i := strings.IndexByte(c, 0)
			if v := in.reach(c[:i], c[i+1:]); v != "" {
				if !strings.HasPrefix(v, "through ") {
					v = "through " + strings.TrimPrefix(c[i+1:], ".") + ": " + v
				}
				n.verdict = v
				break
			}
		}
	}
	n.state = 2
	return n.verdict
}

var lifecycle = regexp.MustCompile(`^(?i:close|shutdown|release|stop|exit|fatal|kill|listen|serve|dial|sleep|wait|lock|unlock|rlock|runlock)`)

func (in *instrumenter) genBan(fd *ast.FuncDecl, pkg *pkgInfo, fileBan string) string {
	if fileBan != "" {
		return "the file imports " + fileBan
	}
	if lifecycle.MatchString(fd.Name.Name) {
		return "the name says that it changes a lifecycle"
	}
	if len(fd.Type.Params.List) == 0 && fd.Recv == nil {
		return "no input"
	}
	for _, f := range fd.Type.Params.List {
		t := f.Type
		if e, ok := t.(*ast.Ellipsis); ok {
			t = e.Elt
		}
		switch t.(type) {
		case *ast.ChanType:
			return "takes a channel"
		case *ast.FuncType:
			return "takes a function"
		}
	}
	return in.reach(pkg.dir, nodeKey(fd))
}

func importNames(f *ast.File) map[string]string {
	m := map[string]string{}
	for _, imp := range f.Imports {
		p, _ := strconv.Unquote(imp.Path.Value)
		nm := path.Base(p)
		if len(nm) > 1 && nm[0] == 'v' && strings.Trim(nm[1:], "0123456789") == "" {
			nm = path.Base(path.Dir(p))
		}
		if imp.Name != nil {
			nm = imp.Name.Name
		}
		m[nm] = p
	}
	return m
}

func bannedImport(p string) bool {
	switch p {
	case "os", "net", "syscall", "io/ioutil", "path/filepath", "plugin", "net/smtp", "net/rpc":
		return true
	}
	return strings.HasPrefix(p, "os/") || strings.HasPrefix(p, "golang.org/x/sys/")
}

var harmless = map[string]string{
	"os":        " Getenv LookupEnv Environ Stdout Stderr Stdin Args File FileMode FileInfo DirEntry PathSeparator PathListSeparator ModePerm Signal Interrupt DevNull Getwd Getpid Hostname IsNotExist IsExist IsPermission PathError Expand ExpandEnv TempDir UserHomeDir ",
	"io/ioutil": " Discard ReadAll NopCloser ",
	"net":       " ParseIP ParseCIDR IP IPNet IPMask CIDRMask IPv4 IPv4Mask IPv4len IPv6len JoinHostPort SplitHostPort Error Addr Conn Listener IPAddr TCPAddr UDPAddr HardwareAddr ParseMAC ",
	"syscall":   " Errno Signal SIGINT SIGTERM ",
}

func riskyCall(imp, sel string) bool {
	switch imp {
	case "os", "io/ioutil", "net", "syscall":
		return !strings.HasPrefix(sel, "Err") && !strings.HasPrefix(sel, "O_") && !strings.Contains(harmless[imp], " "+sel+" ")
	case "path/filepath":
		return sel == "Glob" || sel == "Walk" || sel == "WalkDir" || sel == "EvalSymlinks"
	case "log":
		return strings.HasPrefix(sel, "Fatal")
	case "net/http":
		switch sel {
		case "Get", "Post", "PostForm", "Head", "DefaultClient", "DefaultTransport", "ListenAndServe", "ListenAndServeTLS", "Serve", "ServeTLS", "ServeFile":
			return true
		}
		return false
	case "runtime":
		return sel == "Goexit" || sel == "LockOSThread"
	}
	return bannedImport(imp)
}
