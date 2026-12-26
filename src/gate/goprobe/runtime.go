//go:build ignore

// Package zz_gateprobe records what wrapped functions receive and return.
// instrument.go copies it into the module under test. Standard library only,
// and only language features of Go 1.12, because it takes the go version of
// the module it lands in.
//
// Environment, read once at start:
//
//	GATE_OUT        absolute path prefix; records go to GATE_OUT.<pid>. Unset: no recording.
//	GATE_GEN        number of generated calls per distinct real input (needs instrument -gen).
//	GATE_DEPTH      nesting depth of rendered values, default 6.
//	GATE_CUT        length of the shown "in" and "out", default 400.
//	GATE_BUDGET_MS  recording time per function, default 3000. After it the function only calls through.
//	GATE_GEN_BUDGET_MS  time for generated calls per function, default 2000 (the whole process: 40 times that).
//	GATE_SEED       any value: crypto/rand.Reader yields the same bytes in every run.
//
// GODEBUG=randautoseed=0,randseednop=1 does the same for math/rand, and
// GOEXPERIMENT=norandomizedheapbase64 (Go 1.26+) for the heap addresses.
//
// Known limit: a map that another goroutine writes while it is rendered is a
// fatal error of the Go runtime that recover cannot stop. Maps are copied under
// TryLock of the mutexes in the structs around them, which covers the usual
// case; for the rest, run again with a lower GATE_DEPTH.
package zz_gateprobe

import (
	"bufio"
	"bytes"
	"context"
	crand "crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"math/big"
	"os"
	"reflect"
	"regexp"
	"runtime"
	"runtime/debug"
	"runtime/pprof"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unicode/utf8"
	"unsafe"
)

const (
	maxInputs   = 3000  // distinct inputs per function and source
	maxCalls    = 30000 // calls per function and source
	maxOutputs  = 50    // distinct outputs kept for one input
	maxElems    = 64    // elements shown per level
	maxBytes    = 20000 // rendering of all arguments; the receiver and each result have maxBytes/2
	maxNodes    = 4000  // values visited per rendering
	maxMap      = 4096  // larger maps are rendered by their size only
	genInputs   = 40    // distinct real inputs that get generated calls
	genDepth    = 10000 // wrapped calls nested in one generated call
	genTimeout  = 2 * time.Second
	genMaxHangs = 10
	genMaxHeap  = 1 << 30
)

// Set by instrument.go: the worktree, and the names of the files it instruments.
var worktreeRoots []string
var sourceFiles []string

var (
	outPath   = os.Getenv("GATE_OUT")
	genPer    = envInt("GATE_GEN", 0)
	maxDepth  = envInt("GATE_DEPTH", 6)
	cutLen    = envInt("GATE_CUT", 400)
	budget    = time.Duration(envInt("GATE_BUDGET_MS", 3000)) * time.Millisecond
	genBudget = time.Duration(envInt("GATE_GEN_BUDGET_MS", 2000)) * time.Millisecond
	startTime = time.Now()
)

func envInt(name string, def int) int {
	if n, err := strconv.Atoi(os.Getenv(name)); err == nil && n >= 0 {
		return n
	}
	return def
}

// seeded is a fixed stream of bytes in place of crypto/rand.
type seeded struct {
	mu   sync.Mutex
	n    uint64
	left []byte
}

func (s *seeded) Read(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range p {
		if len(s.left) == 0 {
			var b [8]byte
			binary.LittleEndian.PutUint64(b[:], s.n)
			s.n++
			h := sha256.Sum256(b[:])
			s.left = h[:]
		}
		p[i] = s.left[0]
		s.left = s.left[1:]
	}
	return len(p), nil
}

func init() {
	if os.Getenv("GATE_SEED") != "" {
		crand.Reader = &seeded{}
	}
}

// --- goroutine marks ---
//
// Profiler labels are the one goroutine-local value that Go offers, and child
// goroutines inherit them. A generated call runs under genMark, so everything
// it calls is known to be generated; Error() runs under quietMark, so that the
// probe never records itself.

//go:linkname getLabels runtime/pprof.runtime_getProfLabel
func getLabels() unsafe.Pointer

//go:linkname setLabels runtime/pprof.runtime_setProfLabel
func setLabels(unsafe.Pointer)

var genMark, quietMark = newMark("gen"), newMark("quiet")

func newMark(v string) unsafe.Pointer {
	old := getLabels()
	pprof.SetGoroutineLabels(pprof.WithLabels(context.Background(), pprof.Labels("gateprobe", v)))
	m := getLabels()
	setLabels(old)
	return m
}

// testNames has the name of the test that a mark stands for.
var testNames sync.Map

// Test marks the goroutine of a test, and those it starts, with its name. A
// program that sets profiler labels itself takes the mark off; its calls are
// recorded without a name.
func Test(name string) {
	if outPath == "" {
		return
	}
	m := newMark(name)
	testNames.Store(m, name)
	setLabels(m)
}

// --- the records file ---

var out struct {
	sync.Mutex
	file   *os.File
	failed bool
}

type line struct {
	Fn     string `json:"fn"`
	K      string `json:"k"`
	In     string `json:"in"`
	V      string `json:"v"`
	Out    string `json:"out"`
	Src    string `json:"src"`
	T      string `json:"t,omitempty"`      // the test that made the call
	InCut  bool   `json:"incut,omitempty"`  // the input rendering is not the whole input
	OutCut bool   `json:"outcut,omitempty"` // the output rendering is not the whole output
	RV     string `json:"rv,omitempty"`     // hash of the results alone, when the call also changed an argument
	Shared bool   `json:"shared,omitempty"` // the call works on a value with a lock that several goroutines use
}

// ended says in the file that a function stopped recording before the tests did,
// because its limits were reached.
type ended struct {
	Fn  string `json:"fn"`
	Off string `json:"off"`
}

// write appends one line with one system call, so that a crash loses nothing.
func write(l interface{}) {
	var b bytes.Buffer
	enc := json.NewEncoder(&b)
	enc.SetEscapeHTML(false)
	if enc.Encode(l) != nil {
		return
	}
	out.Lock()
	defer out.Unlock()
	if out.file == nil && !out.failed {
		f, err := os.OpenFile(outPath+"."+strconv.Itoa(os.Getpid()), os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0644)
		if err != nil {
			fmt.Fprintln(os.Stderr, "gateprobe:", err)
			out.failed = true
			return
		}
		out.file = f
	}
	if out.file != nil {
		out.file.Write(b.Bytes())
	}
}

func hash(s string) string {
	h := sha256.Sum256([]byte(s))
	return hex.EncodeToString(h[:8])
}

func cut(s string) string {
	if len(s) <= cutLen {
		return s
	}
	n := cutLen
	for n > 0 && !utf8.RuneStart(s[n]) {
		n--
	}
	return s[:n]
}

// --- functions and calls ---

// Fn is the state of one wrapped function.
type Fn struct {
	name     string
	recv     bool
	variadic bool
	gen      bool
	modes    string
	real     side
	genn     side

	genLeft  int32 // real inputs that may still get generated calls
	genSpent int64
}

// side counts one source of calls: real or generated.
type side struct {
	fn    string
	src   string
	off   int32
	calls int32
	spent int64
	mu    sync.Mutex
	seen  map[string]map[string]bool // input hash to output hashes
}

// New makes the state of a function. flags: r receiver, v variadic, g may be
// called with generated inputs. modes has one letter per receiver and argument.
func New(name, flags, modes string) *Fn {
	f := &Fn{name: name, modes: modes, genLeft: genInputs}
	f.recv = strings.Contains(flags, "r")
	f.variadic = strings.Contains(flags, "v")
	f.gen = strings.Contains(flags, "g") && genPer > 0
	f.real.fn, f.real.src = name, "real"
	f.genn.fn, f.genn.src = name, "gen"
	return f
}

// Call is one recorded call.
type Call struct {
	f       *Fn
	s       *side
	src     string
	test    string
	mute    bool   // keep the nesting count, record nothing
	nested  *int32 // nesting count of the generated call around this one
	done    bool
	fresh   bool // first call with this input
	args    []interface{}
	before  []string // rendering of each argument that the call could change
	content []string // what in-memory writers held before the call
	k, in   string
	inCut   bool
	start   time.Time
}

// Enter returns nil when the call is not recorded.
func (f *Fn) Enter() *Call {
	if outPath == "" {
		return nil
	}
	mark := getLabels()
	if mark == genMark {
		c := &Call{f: f, s: &f.genn, src: "gen", nested: (*int32)(atomic.LoadPointer(&genNested))}
		c.mute = !f.genn.admit()
		if atomic.AddInt32(c.nested, 1) > genDepth {
			atomic.AddInt32(c.nested, -1)
			panic(errDeep)
		}
		return c
	}
	if mark == quietMark || !f.real.admit() {
		return nil
	}
	c := &Call{f: f, s: &f.real, src: "real"}
	if t, ok := testNames.Load(mark); ok {
		c.test = t.(string)
	}
	return c
}

func (s *side) admit() bool {
	if atomic.LoadInt32(&s.off) != 0 {
		return false
	}
	if atomic.AddInt32(&s.calls, 1) > maxCalls {
		s.stop()
		return false
	}
	return true
}

func (s *side) stop() {
	if atomic.CompareAndSwapInt32(&s.off, 0, 1) {
		write(&ended{s.fn, s.src})
	}
}

func (s *side) spend(from time.Time) {
	if atomic.AddInt64(&s.spent, int64(time.Since(from))) > int64(budget) {
		s.stop()
	}
}

// In renders the receiver and the arguments before the call.
func (c *Call) In(args ...interface{}) {
	if c.mute {
		return
	}
	c.start = time.Now()
	c.args = args
	c.before = make([]string, len(args))
	c.content = make([]string, len(args))
	first := 0
	if c.f.recv {
		first = 1
	}
	each := maxBytes
	if n := len(args) - first; n > 1 {
		each = maxBytes / n
		if each < maxBytes/8 {
			each = maxBytes / 8
		}
	}
	var b strings.Builder
	put := func(i, max int, label string) {
		s, part := c.renderIn(i, max)
		c.before[i] = s
		c.inCut = c.inCut || part
		if b.Len() > 0 {
			b.WriteByte(' ')
		}
		b.WriteString(label)
		b.WriteByte('=')
		b.WriteString(s)
	}
	for i := first; i < len(args); i++ {
		put(i, each, "arg"+strconv.Itoa(i-first))
	}
	if first == 1 {
		put(0, maxBytes/2, "recv")
	}
	c.in = b.String()
	c.k = hash(c.in)

	s := c.s
	s.mu.Lock()
	if s.seen == nil {
		s.seen = map[string]map[string]bool{}
	}
	outs, ok := s.seen[c.k]
	if !ok {
		if len(s.seen) >= maxInputs {
			s.stop()
			c.mute = true
		} else {
			s.seen[c.k] = map[string]bool{}
			c.fresh = true
		}
	} else if len(outs) >= maxOutputs {
		c.mute = true
	}
	s.mu.Unlock()
	s.spend(c.start)
}

// renderIn renders argument i the way it is shown as an input.
func (c *Call) renderIn(i, max int) (string, bool) {
	a := c.args[i]
	mode := byte('.')
	if i < len(c.f.modes) {
		mode = c.f.modes[i]
	}
	r := &rd{max: max, now: c.start}
	if text, ok := writerContent(a); ok && mode != 'r' {
		// Where output is collected: what it holds already is no input, and what
		// the call adds is part of the output.
		c.content[i] = text
		return typeName(reflect.TypeOf(a)), text != ""
	}
	if mode != '.' && !inMemory(a) {
		if a == nil {
			return "nil", false
		}
		return typeName(reflect.TypeOf(a)), true
	}
	r.top(reflect.ValueOf(a))
	return string(r.b), r.part
}

// Done renders the results and what the call changed in its arguments.
func (c *Call) Done(results ...interface{}) {
	c.done = true
	if c.mute {
		return
	}
	from := time.Now()
	r := &rd{out: true, now: c.start}
	for i, v := range results {
		if i > 0 {
			r.b = append(r.b, ", "...)
		}
		r.max = len(r.b) + maxBytes/2
		r.nodes, r.full = 0, false
		r.top(reflect.ValueOf(v))
	}
	c.finish(r, from)
}

func (c *Call) finish(r *rd, from time.Time) {
	full := string(r.b)
	shown := full
	bare, rv := len(full), ""
	for i, a := range c.args {
		label := " mutated recv="
		if !c.f.recv {
			label = " mutated arg" + strconv.Itoa(i) + "="
		} else if i > 0 {
			label = " mutated arg" + strconv.Itoa(i-1) + "="
		}
		if text, ok := writerContent(a); ok && (i >= len(c.f.modes) || c.f.modes[i] != 'r') {
			if text != c.content[i] {
				if strings.HasPrefix(text, c.content[i]) {
					text = "+" + quote(text[len(c.content[i]):])
				} else {
					text = quote(text)
				}
				full += label + text
				shown += label + text
			}
			continue
		}
		if a == nil || !info(reflect.TypeOf(a)).shares {
			continue
		}
		max := maxBytes
		if i == 0 && c.f.recv {
			max = maxBytes / 2
		} else if n := len(c.args); n > 1 {
			max = c.argMax()
		}
		after, part := c.renderIn(i, max)
		r.part = r.part || part && !c.inCut
		if after == c.before[i] {
			continue
		}
		full += label + after
		// Show the place that changed, not the start of a long value.
		p := 0
		for p < len(after) && p < len(c.before[i]) && after[p] == c.before[i][p] {
			p++
		}
		if p > 120 {
			p -= 60
			for p > 0 && !utf8.RuneStart(after[p]) {
				p--
			}
			after = "~" + after[p:]
		}
		shown += label + after
	}
	v := hash(full)
	if len(full) > bare {
		rv = hash(full[:bare])
	}
	s := c.s
	s.mu.Lock()
	outs := s.seen[c.k]
	write1 := outs != nil && !outs[v] && len(outs) < maxOutputs
	if write1 {
		outs[v] = true
	}
	s.mu.Unlock()
	if write1 {
		write(&line{c.f.name, c.k, cut(c.in), v, cut(shown), c.src, c.test, c.inCut, r.part, rv, c.isShared()})
	}
	s.spend(from)
}

// owners has the goroutine that first used a value with a lock, or "" after
// another one did.
var owners sync.Map

// isShared says whether the receiver or an argument has a lock or atomic fields and is in
// use by more than one goroutine. What such a value holds after a call depends
// on what the others did meanwhile.
func (c *Call) isShared() bool {
	me := ""
	for _, a := range c.args {
		if a == nil {
			continue
		}
		v := reflect.ValueOf(a)
		if v.Kind() != reflect.Ptr || v.IsNil() || v.Type().Elem().Kind() != reflect.Struct || len(info(v.Type().Elem()).locks) == 0 && !info(v.Type().Elem()).atomics {
			continue
		}
		if me == "" {
			var buf [40]byte
			me = strings.SplitN(string(buf[:runtime.Stack(buf[:], false)]), "[", 2)[0]
		}
		first, seen := owners.LoadOrStore(v.Pointer(), me)
		if seen && first != me {
			if first != "" {
				owners.Store(v.Pointer(), "")
			}
			return true
		}
	}
	return false
}

func (c *Call) argMax() int {
	n := len(c.args)
	if c.f.recv {
		n--
	}
	if n <= 1 {
		return maxBytes
	}
	if maxBytes/n < maxBytes/8 {
		return maxBytes / 8
	}
	return maxBytes / n
}

// Exit is deferred by the wrapper. It records a panic and lets it go on.
// runtime.Goexit (t.FailNow, t.Skip) leaves no record.
func (c *Call) Exit() {
	if c.nested != nil {
		atomic.AddInt32(c.nested, -1)
	}
	if c.done {
		return
	}
	v := recover()
	if v == nil {
		return
	}
	if v != interface{}(errDeep) && !c.mute && c.before != nil {
		c.panicked(v)
	}
	panic(v)
}

func (c *Call) panicked(v interface{}) {
	defer func() { recover() }()
	from := time.Now()
	r := &rd{out: true, now: c.start, max: maxBytes / 2}
	r.b = append(r.b, "panic: "...)
	if e, ok := v.(runtime.Error); ok {
		r.b = append(r.b, normalize(e.Error())...)
	} else {
		r.top(reflect.ValueOf(v))
	}
	c.finish(r, from)
}

// --- rendering ---

// rd renders one value. It never calls user code, except Error() when out is set.
type rd struct {
	b     []byte
	max   int
	nodes int
	full  bool
	part  bool // something was left out
	out   bool
	now   time.Time
	path  []step
	locks []reflect.Value
}

type step struct {
	p unsafe.Pointer
	t reflect.Type
}

func (r *rd) top(v reflect.Value) {
	// Values can change under us: a torn slice header must not kill the process.
	old := debug.SetPanicOnFault(true)
	defer debug.SetPanicOnFault(old)
	defer func() {
		if e := recover(); e != nil {
			r.s("<unreadable>")
			r.part = true
		}
	}()
	r.val(v, 0, true)
}

func (r *rd) s(s string) { r.b = append(r.b, s...) }

func (r *rd) stop() bool {
	if r.full {
		return true
	}
	r.nodes++
	if len(r.b) > r.max || r.nodes > maxNodes {
		r.full, r.part = true, true
		r.s("~")
		return true
	}
	return false
}

const (
	plainType = iota
	skipType  // sync: left out
	atomicType
	nameType // rendered by the type name only
	timeType
	valueType // reflect.Value
	rtype     // *reflect.rtype
	bufferType
	builderType
	stringsReader
	bytesReader
	regexpType
	bigType
	locationType
)

type tinfo struct {
	name    string
	special int
	shares  bool // a callee can change something that the caller sees
	isErr   bool
	fields  []finfo
	locks   []int
	atomics bool
	place   [2]int // the fields with a file name and a line number, when it has both
}

type finfo struct {
	name   string
	off    uintptr
	t      reflect.Type
	byName bool // interface of io, context: type name only
}

var (
	infos     sync.Map
	errorType = reflect.TypeOf((*error)(nil)).Elem()
	mutexType = reflect.TypeOf(sync.Mutex{})
	rwType    = reflect.TypeOf(sync.RWMutex{})
	rtypeType = reflect.TypeOf(reflect.TypeOf(0))
	specials  = map[reflect.Type]int{
		reflect.TypeOf(time.Time{}):       timeType,
		reflect.TypeOf(time.Location{}):   locationType,
		reflect.TypeOf(reflect.Value{}):   valueType,
		rtypeType:                         rtype,
		reflect.TypeOf(bytes.Buffer{}):    bufferType,
		reflect.TypeOf(strings.Builder{}): builderType,
		reflect.TypeOf(strings.Reader{}):  stringsReader,
		reflect.TypeOf(bytes.Reader{}):    bytesReader,
		reflect.TypeOf(regexp.Regexp{}):   regexpType,
		reflect.TypeOf(big.Int{}):         bigType,
	}
)

func info(t reflect.Type) *tinfo {
	if i, ok := infos.Load(t); ok {
		return i.(*tinfo)
	}
	i := &tinfo{name: t.String(), special: specials[t]}
	i.isErr = t.Kind() != reflect.Interface && t.Implements(errorType)
	i.shares = shares(t, 0)
	pkg := t.PkgPath()
	if i.special == plainType && pkg != "" && t.Kind() != reflect.Interface {
		switch {
		case pkg == "sync":
			i.special = skipType
		case pkg == "sync/atomic" && t.Kind() == reflect.Struct:
			i.special = atomicType
		case t.Kind() == reflect.Struct && nameOnly(pkg, t.Name()):
			i.special = nameType
		}
	}
	if t.Kind() == reflect.Struct && i.special == plainType {
		for n := 0; n < t.NumField(); n++ {
			f := t.Field(n)
			ft := f.Type
			for ft.Kind() == reflect.Ptr {
				ft = ft.Elem()
			}
			if ft == mutexType || ft == rwType {
				i.locks = append(i.locks, n)
			}
			if f.Name == "_" || ft.PkgPath() == "sync" {
				continue
			}
			i.atomics = i.atomics || ft.PkgPath() == "sync/atomic"
			if k := f.Type.Kind(); k == reflect.String && (f.Name == "File" || f.Name == "Filename" || f.Name == "file") {
				i.place[0] = len(i.fields) + 1
			} else if k == reflect.Int && (f.Name == "Line" || f.Name == "line") {
				i.place[1] = len(i.fields) + 1
			}
			if pkg == "fmt" && (t.Name() == "fmt" && (f.Name == "buf" || f.Name == "intbuf") || t.Name() == "pp" && (f.Name == "arg" || f.Name == "value")) {
				continue // a fmt.State is reused: these hold leftovers of earlier calls
			}
			byName := ft.Kind() == reflect.Interface && (ft.PkgPath() == "io" || ft.PkgPath() == "context")
			i.fields = append(i.fields, finfo{f.Name, f.Offset, f.Type, byName})
		}
	}
	infos.Store(t, i)
	return i
}

func typeName(t reflect.Type) string { return info(t).name }

// nameOnly lists standard library structs that hold handles, locks or seeds.
func nameOnly(pkg, name string) bool {
	switch pkg {
	case "os", "testing", "log", "runtime", "syscall", "os/exec", "os/signal", "crypto/tls", "bufio",
		"text/template", "html/template", "math/rand", "math/rand/v2", "context", "database/sql",
		"net/http/httptrace", "net/textproto", "encoding/json", "encoding/xml", "encoding/gob",
		"compress/gzip", "compress/flate", "compress/zlib", "text/tabwriter", "unique", "weak":
		if pkg == "encoding/json" || pkg == "encoding/xml" {
			return name == "Decoder" || name == "Encoder"
		}
		return !strings.HasSuffix(name, "Error")
	case "net":
		return !strings.Contains(name, "Addr") && !strings.HasSuffix(name, "Error") && name != "IPNet"
	case "net/http":
		switch name {
		case "Server", "Transport", "Client", "conn", "response", "body", "ServeMux":
			return true
		}
	case "net/http/httptest":
		return name == "Server"
	}
	return strings.HasPrefix(pkg, "runtime/") || strings.HasPrefix(pkg, "internal/")
}

func shares(t reflect.Type, depth int) bool {
	switch t.Kind() {
	case reflect.Ptr, reflect.Map, reflect.Slice, reflect.Interface:
		return true
	case reflect.Array:
		return shares(t.Elem(), depth+1)
	case reflect.Struct:
		if _, ok := specials[t]; ok && t.Name() == "Time" {
			return false
		}
		for i := 0; i < t.NumField(); i++ {
			if depth > 4 || shares(t.Field(i).Type, depth+1) {
				return true
			}
		}
	}
	return false
}

// val renders v, which must not carry the read-only flag of reflect.
func (r *rd) val(v reflect.Value, depth int, typed bool) {
	if r.stop() {
		return
	}
	if !v.IsValid() {
		r.s("nil")
		return
	}
	t := v.Type()
	k := t.Kind()
	if k == reflect.Interface {
		if v.IsNil() {
			r.s("nil")
			return
		}
		r.val(v.Elem(), depth, true)
		return
	}
	ti := info(t)
	if r.out && ti.isErr && ti.special == plainType && !((k == reflect.Ptr || k == reflect.Map || k == reflect.Slice || k == reflect.Func) && v.IsNil()) {
		r.s(ti.name + "(" + quote(errorText(v)) + ")")
		typed = false
	}
	if ti.special == atomicType {
		r.atomic(v, depth)
		return
	}
	if ti.special != plainType {
		r.special(v, ti)
		return
	}
	if k == reflect.Ptr {
		if v.IsNil() {
			if typed {
				r.s("(" + ti.name + ")")
			}
			r.s("nil")
			return
		}
		et := t.Elem()
		if s := info(et).special; s != plainType {
			r.s("&")
			if s == atomicType {
				r.atomic(v.Elem(), depth)
			} else {
				r.special(v.Elem(), info(et))
			}
			return
		}
		p := unsafe.Pointer(v.Pointer())
		for i := len(r.path) - 1; i >= 0; i-- {
			if r.path[i].p == p && r.path[i].t == t {
				r.s("<cycle " + strconv.Itoa(len(r.path)-i) + ">")
				return
			}
		}
		if typed {
			r.s(ti.name)
		} else {
			r.s("&")
		}
		r.path = append(r.path, step{p, t})
		ek := et.Kind()
		wrap := typed && ek != reflect.Struct && ek != reflect.Slice && ek != reflect.Map && ek != reflect.Array
		if wrap {
			r.s("(")
		}
		r.val(v.Elem(), depth, false)
		if wrap {
			r.s(")")
		}
		r.path = r.path[:len(r.path)-1]
		return
	}
	switch k {
	case reflect.Struct, reflect.Slice, reflect.Array, reflect.Map:
		if typed && !(t.PkgPath() == "" && k == reflect.Slice && t.Elem().Kind() == reflect.Uint8) {
			r.s(ti.name)
		}
		if depth >= maxDepth && !isBytes(t) {
			if k == reflect.Struct {
				if v.NumField() > 0 && !v.IsZero() {
					r.s("{~}")
					r.part = true
				} else {
					r.s("{}")
				}
				return
			}
			n := v.Len()
			if n > 0 {
				r.part = true
			}
			r.s("[~" + strconv.Itoa(n) + "]")
			return
		}
	case reflect.String, reflect.Bool, reflect.Int, reflect.Float64:
		if typed && t.PkgPath() == "" {
			typed = false
		}
		fallthrough
	default:
		if typed {
			r.s(ti.name + "(")
			defer func() { r.s(")") }()
		}
	}
	switch k {
	case reflect.Bool:
		r.b = strconv.AppendBool(r.b, v.Bool())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		if x := v.Int(); x > 1e9 && r.clock(x) {
			return
		}
		r.b = strconv.AppendInt(r.b, v.Int(), 10)
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		if x := v.Uint(); x > 1e9 && x < 1<<62 && r.clock(int64(x)) {
			return
		}
		r.b = strconv.AppendUint(r.b, v.Uint(), 10)
	case reflect.Float32:
		r.b = strconv.AppendFloat(r.b, v.Float(), 'g', -1, 32)
	case reflect.Float64:
		r.b = strconv.AppendFloat(r.b, v.Float(), 'g', -1, 64)
	case reflect.Complex64, reflect.Complex128:
		r.s(fmt.Sprint(v.Complex()))
	case reflect.String:
		r.s(quote(v.String()))
	case reflect.Uintptr:
		r.s("uintptr")
	case reflect.Func, reflect.Chan, reflect.UnsafePointer:
		if v.Pointer() == 0 {
			r.s("nil")
			return
		}
		r.part = true
		if k == reflect.Func {
			r.s("func")
		} else if k == reflect.Chan {
			r.s("chan")
		} else {
			r.s("pointer")
		}
	case reflect.Slice, reflect.Array:
		r.list(v, t, depth)
	case reflect.Map:
		r.mapping(v, depth)
	case reflect.Struct:
		r.structure(v, ti, depth)
	}
}

func isBytes(t reflect.Type) bool {
	return (t.Kind() == reflect.Slice || t.Kind() == reflect.Array) && t.Elem().Kind() == reflect.Uint8
}

func (r *rd) list(v reflect.Value, t reflect.Type, depth int) {
	if t.Kind() == reflect.Slice && v.IsNil() {
		r.s("nil")
		return
	}
	n := v.Len()
	if isBytes(t) {
		if t.Kind() == reflect.Slice {
			r.s("b" + quote(string(v.Bytes())))
			return
		}
		b := make([]byte, n)
		for i := range b {
			b[i] = byte(v.Index(i).Uint())
		}
		r.s("b" + quote(string(b)))
		return
	}
	r.s("[")
	for i := 0; i < n && i < maxElems && !r.full; i++ {
		if i > 0 {
			r.s(" ")
		}
		r.val(v.Index(i), depth+1, false)
	}
	if n > maxElems && !r.full {
		r.s(" ~+" + strconv.Itoa(n-maxElems))
		if k := t.Elem().Kind(); (k <= reflect.Complex128 || k == reflect.String) && n <= 200000 {
			// Cheap elements: the rest is hidden, but it still counts.
			rest := &rd{max: math.MaxInt32, nodes: math.MinInt32}
			for i := maxElems; i < n; i++ {
				rest.val(v.Index(i), depth+1, false)
				rest.s(" ")
			}
			r.s(":" + hash(string(rest.b)))
		} else {
			r.part = true
		}
	}
	r.s("]")
}

func (r *rd) structure(v reflect.Value, ti *tinfo, depth int) {
	if !v.CanAddr() {
		c := reflect.New(v.Type()).Elem()
		c.Set(v)
		v = c
	}
	base := unsafe.Pointer(v.UnsafeAddr())
	n := len(r.locks)
	for _, i := range ti.locks {
		r.locks = append(r.locks, open(v.Field(i)))
	}
	moves := false
	if ti.place[0] > 0 && ti.place[1] > 0 {
		f := &ti.fields[ti.place[0]-1]
		name := field(base, f.off, f.t).String()
		for _, s := range sourceFiles {
			moves = moves || name == s || strings.HasSuffix(name, "/"+s)
		}
	}
	r.s("{")
	first := true
	for i := range ti.fields {
		f := &ti.fields[i]
		fv := field(base, f.off, f.t)
		// Zero fields are left out, so that a new field does not change the
		// rendering of every value that does not use it.
		if fv.IsZero() {
			continue
		}
		if r.full {
			break
		}
		if !first {
			r.s(" ")
		}
		first = false
		r.s(f.name + ":")
		if moves && i == ti.place[1]-1 {
			r.s("N") // see withoutLine
			continue
		}
		if f.byName {
			if e := fv.Elem(); e.IsValid() && !inMemoryType(e.Type()) {
				r.s(typeName(e.Type()))
				r.part = true
				continue
			}
		}
		r.val(fv, depth+1, false)
	}
	r.s("}")
	r.locks = r.locks[:n]
	runtime.KeepAlive(v)
}

// atomic renders what a sync/atomic value holds, like a field of the plain type:
// a field that becomes atomic still holds the same.
func (r *rd) atomic(v reflect.Value, depth int) {
	if !v.CanAddr() {
		c := reflect.New(v.Type()).Elem()
		c.Set(v)
		v = c
	}
	if p, ok := v.Addr().Interface().(*atomic.Value); ok {
		r.val(reflect.ValueOf(p.Load()), depth, true)
		return
	}
	f, ok := v.Type().FieldByName("v")
	if !ok {
		r.s("atomic")
		r.part = true
		return
	}
	x := field(unsafe.Pointer(v.UnsafeAddr()), f.Offset, f.Type)
	switch {
	case v.Type().Name() == "Bool":
		r.s(strconv.FormatBool(!x.IsZero()))
	case x.Kind() == reflect.UnsafePointer:
		// Pointer[T] starts with a field of type [0]*T.
		if t := v.Type().Field(0).Type; t.Kind() == reflect.Array {
			r.val(field(unsafe.Pointer(v.UnsafeAddr()), f.Offset, t.Elem()), depth, false)
		}
	default:
		r.val(x, depth, false)
	}
}

// field reads a field at an address, which also works for unexported ones.
func field(base unsafe.Pointer, off uintptr, t reflect.Type) reflect.Value {
	return reflect.NewAt(t, unsafe.Pointer(uintptr(base)+off)).Elem()
}

// open drops the read-only flag of an addressable value.
func open(v reflect.Value) reflect.Value {
	return reflect.NewAt(v.Type(), unsafe.Pointer(v.UnsafeAddr())).Elem()
}

type entry struct {
	k, v reflect.Value
	ks   string
	vs   string
}

func (r *rd) mapping(v reflect.Value, depth int) {
	if v.IsNil() {
		r.s("nil")
		return
	}
	if n := v.Len(); n > maxMap {
		r.s("map[~" + strconv.Itoa(n) + "]")
		r.part = true
		return
	}
	es, ok := r.snapshot(v)
	if !ok {
		r.s("map[busy]")
		r.part = true
		return
	}
	for i := range es {
		es[i].ks = r.sub(es[i].k, depth)
	}
	sort.SliceStable(es, func(i, j int) bool { return es[i].ks < es[j].ks })
	for i := 1; i < len(es); i++ {
		if es[i].ks == es[i-1].ks { // keys that look the same: order by value too
			for j := range es {
				es[j].vs = r.sub(es[j].v, depth)
			}
			sort.SliceStable(es, func(i, j int) bool {
				if es[i].ks != es[j].ks {
					return es[i].ks < es[j].ks
				}
				return es[i].vs < es[j].vs
			})
			break
		}
	}
	r.s("map[")
	for i := range es {
		if r.full {
			break
		}
		if i == maxElems {
			r.s(" ~+" + strconv.Itoa(len(es)-i))
			r.part = true
			break
		}
		if i > 0 {
			r.s(" ")
		}
		r.s(es[i].ks + ":")
		r.val(es[i].v, depth+1, false)
	}
	r.s("]")
}

func (r *rd) sub(v reflect.Value, depth int) string {
	s := &rd{max: 2000, out: r.out, now: r.now, path: r.path, locks: r.locks}
	s.val(v, depth+1, false)
	r.part = r.part || s.part
	return string(s.b)
}

// snapshot copies a map while it holds the mutexes of the structs around it,
// if it can get them within a moment. When it cannot, somebody may be writing:
// reading would risk a fatal error, so the map is not read at all.
func (r *rd) snapshot(v reflect.Value) ([]entry, bool) {
	var held []func()
	defer func() {
		for _, f := range held {
			f()
		}
	}()
	seen := map[unsafe.Pointer]bool{}
	for _, l := range r.locks {
		for l.Kind() == reflect.Ptr {
			if l.IsNil() {
				break
			}
			l = l.Elem()
		}
		if l.Kind() == reflect.Ptr {
			continue
		}
		p := unsafe.Pointer(l.UnsafeAddr())
		if seen[p] {
			continue
		}
		seen[p] = true
		got := false
		for try := 0; try < 20 && !got; try++ {
			if try > 0 {
				runtime.Gosched()
			}
			if l.Type() == mutexType {
				m := (*sync.Mutex)(p)
				if got = m.TryLock(); got {
					held = append(held, m.Unlock)
				}
			} else {
				m := (*sync.RWMutex)(p)
				if got = m.TryRLock(); got {
					held = append(held, m.RUnlock)
				}
			}
		}
		if !got {
			return nil, false
		}
	}
	es := make([]entry, 0, v.Len())
	for it := v.MapRange(); it.Next() && len(es) <= maxMap; {
		es = append(es, entry{k: it.Key(), v: it.Value()})
	}
	return es, true
}

func (r *rd) special(v reflect.Value, ti *tinfo) {
	switch ti.special {
	case skipType:
		r.s("sync")
	case nameType:
		r.s(ti.name)
		r.part = true
	case timeType:
		r.time(v.Interface().(time.Time))
	case locationType:
		if v.CanAddr() {
			r.s("Location(" + v.Addr().Interface().(*time.Location).String() + ")")
		}
	case valueType:
		x := v.Interface().(reflect.Value)
		r.s("reflect.Value(")
		if x.IsValid() && !x.CanInterface() {
			if x.CanAddr() {
				x = open(x)
			} else {
				r.s(typeName(x.Type()))
				r.part = true
				x = reflect.Value{}
			}
		}
		if len(r.path) > 20 {
			r.s("~")
			r.part = true
		} else {
			r.path = append(r.path, step{})
			r.val(x, len(r.path)/4, true)
			r.path = r.path[:len(r.path)-1]
		}
		r.s(")")
	case rtype:
		if v.CanAddr() {
			r.s("type " + v.Addr().Interface().(reflect.Type).String())
		} else {
			r.s("type")
		}
	default:
		if !v.CanAddr() {
			c := reflect.New(v.Type()).Elem()
			c.Set(v)
			v = c
		}
		r.s(ti.name + "(")
		switch p := v.Addr().Interface().(type) {
		case *bytes.Buffer:
			r.s(quote(string(p.Bytes())))
		case *strings.Builder:
			r.s(quote(p.String()))
		case *strings.Reader:
			s, i := v.Field(0).String(), v.Field(1).Int()
			if i >= 0 && i <= int64(len(s)) {
				r.s(quote(s[i:]))
			}
		case *bytes.Reader:
			s, i := v.Field(0).Bytes(), v.Field(1).Int()
			if i >= 0 && i <= int64(len(s)) {
				r.s(quote(string(s[i:])))
			}
		case *regexp.Regexp:
			r.s(quote(p.String()))
		case *big.Int:
			if p.BitLen() < 20000 {
				r.s(p.String())
			} else {
				r.s(hash(string(p.Bytes())))
			}
		}
		r.s(")")
	}
}

// time renders a time in UTC. A time that was read from the clock in this run
// is rendered by its distance from the call, in steps of 10 seconds, because it
// is another one in every run.
func (r *rd) time(t time.Time) {
	d := t.Sub(r.now)
	close := d < time.Hour && d > -time.Hour
	if t.Nanosecond()%1000 != 0 {
		close = d < 48*time.Hour && d > -48*time.Hour
	}
	if close {
		r.s("time(now" + near(d) + ")")
		return
	}
	r.s("time(" + t.UTC().Format(time.RFC3339Nano))
	if l := t.Location().String(); l != "UTC" {
		r.s(" " + l)
	}
	r.s(")")
}

// clock renders a number that is the time of this run in seconds, milli-, micro-
// or nanoseconds since 1970 by its distance from the call, like time does.
func (r *rd) clock(x int64) bool {
	unit := int64(1)
	for unit < int64(time.Second) && x/unit > 1e10 {
		unit *= 1000
	}
	d := time.Duration(x/unit-r.now.Unix()) * time.Second
	if d > time.Hour || d < -time.Hour {
		return false
	}
	r.s("clock(" + strconv.FormatInt(unit, 10) + near(d) + ")")
	return true
}

// near is a distance from now in steps of 10 seconds, "" for none. The steps
// end at odd places, because distances such as 5 or 60 seconds are common.
func near(d time.Duration) string {
	if n := int64(math.Floor((d.Seconds()+4.6)/10)) * 10; n != 0 {
		return fmt.Sprintf("%+ds", n)
	}
	return ""
}

// stamps are the usual texts of a moment, with the layouts to read them.
var stamps = []struct {
	re      *regexp.Regexp
	layouts []string
}{
	{regexp.MustCompile(`[A-Z][a-z]{2}, [0-9]{2} [A-Z][a-z]{2} [0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2} (?:[A-Z]{3}|[+-][0-9]{4})`), []string{time.RFC1123, time.RFC1123Z}},
	{regexp.MustCompile(`[0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:?[0-9]{2})?`), []string{time.RFC3339, "2006-01-02T15:04:05Z0700", "2006-01-02 15:04:05Z07:00", "2006-01-02T15:04:05", "2006-01-02 15:04:05"}},
	{regexp.MustCompile(`[0-9]{4}/[0-9]{2}/[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?`), []string{"2006/01/02 15:04:05"}},
}

// thisYear is what a text must contain to be looked at for a moment of this run.
var thisYear = strconv.Itoa(startTime.Year())

// moments replaces the texts of moments within an hour of this run. The digits
// become 0, so that a change of the layout still shows.
func moments(s string) string {
	now := time.Now()
	for _, st := range stamps {
		s = st.re.ReplaceAllStringFunc(s, func(m string) string {
			for _, l := range st.layouts {
				for _, zone := range []*time.Location{time.UTC, time.Local} {
					t, err := time.ParseInLocation(l, m, zone)
					if err != nil {
						break
					}
					if d := t.Sub(now); d < time.Hour && d > -time.Hour {
						b := []byte(m)
						for i := range b {
							if b[i] >= '0' && b[i] <= '9' {
								b[i] = '0'
							}
						}
						text := string(b)
						if i := strings.IndexByte(text, '.'); i > 0 {
							// Trailing zeros of a fraction are often not written.
							j := i + 1
							for j < len(text) && text[j] == '0' {
								j++
							}
							text = text[:i+1] + "000000000"[:(j-i+1)/3*3] + text[j:]
						}
						return "now" + near(d) + "(" + text + ")"
					}
				}
			}
			return m
		})
	}
	return s
}

func errorText(v reflect.Value) (s string) {
	old := getLabels()
	setLabels(quietMark)
	defer setLabels(old)
	defer func() {
		if recover() != nil {
			s = "<Error panics>"
		}
	}()
	return v.Interface().(error).Error()
}

// quote shows a string of any length; a long one is cut, but its hash counts.
func quote(s string) string {
	s = normalize(s)
	if len(s) <= 1024 {
		return strconv.Quote(s)
	}
	return strconv.Quote(s[:1024]) + "~" + strconv.Itoa(len(s)) + ":" + hash(s)
}

var (
	pointer = regexp.MustCompile(`\)\(0x[0-9a-f]{6,12}\)`)
	address = regexp.MustCompile(`0x[0-9a-f]{6,12}\b`)
	stack   = regexp.MustCompile(`goroutine [0-9]+ \[[^\]\n]*\]:\n(?:[^\n]+\n?)*`)
	tempDir = regexp.MustCompile(`(/tmp/[^/\s"']*?)[0-9]{6,}`)
)

var heapObject = uint64(uintptr(unsafe.Pointer(New("heap", "", ""))))

// normalize takes out what differs from run to run: heap and function addresses,
// lines of the changed files,
// stack traces, the current time, the place of the worktree and the random numbers of temporary
// directories.
func normalize(s string) string {
	if strings.Contains(s, ")(0x") {
		s = pointer.ReplaceAllString(s, ")(0xADDR)") // the pointers of %#v
	}
	if strings.Contains(s, "0x") {
		s = address.ReplaceAllStringFunc(s, func(m string) string {
			// The heap starts at a random place since Go 1.26: only a number
			// near a known heap object is an address.
			if x, err := strconv.ParseUint(m[2:], 16, 64); err == nil {
				if x>>36 == heapObject>>36 {
					return "0xADDR"
				}
				if f := runtime.FuncForPC(uintptr(x)); f != nil && uint64(f.Entry()) == x {
					return "0xFUNC"
				}
			}
			return m
		})
	}
	if strings.Contains(s, "goroutine ") {
		s = stack.ReplaceAllString(s, "goroutine N [stack]")
	}
	if strings.Contains(s, ".go:") {
		for _, name := range sourceFiles {
			s = withoutLine(s, name)
		}
	}
	if len(s) >= 19 && strings.Contains(s, thisYear) {
		s = moments(s)
	}
	if strings.IndexByte(s, '/') >= 0 {
		for _, root := range worktreeRoots {
			if strings.Contains(s, root) {
				s = strings.Replace(s, root, "$ROOT", -1)
			}
		}
		if strings.Contains(s, "/tmp/") {
			s = tempDir.ReplaceAllString(s, "${1}N")
		}
	}
	return s
}

// withoutLine takes the line numbers out of `name:123`. They are places in the
// changed files, which move with every line that is added above them.
func withoutLine(s, name string) string {
	if !strings.Contains(s, name+":") {
		return s
	}
	var b strings.Builder
	for {
		i := strings.Index(s, name+":")
		if i < 0 {
			break
		}
		end := i + len(name) + 1
		b.WriteString(s[:end])
		whole := i == 0 || !(s[i-1] == '_' || s[i-1] == '-' || s[i-1] == '.' || s[i-1] >= '0' && s[i-1] <= '9' || s[i-1] >= 'a' && s[i-1] <= 'z' || s[i-1] >= 'A' && s[i-1] <= 'Z')
		s = s[end:]
		if whole {
			n := 0
			for n < len(s) && s[n] >= '0' && s[n] <= '9' {
				n++
			}
			if n > 0 {
				b.WriteByte('N')
				s = s[n:]
			}
		}
	}
	return b.String() + s
}

// --- in-memory readers and writers ---

func inMemoryType(t reflect.Type) bool {
	if t.Kind() == reflect.Ptr {
		switch specials[t.Elem()] {
		case bufferType, builderType, stringsReader, bytesReader:
			return true
		}
	}
	return false
}

func inMemory(a interface{}) bool { return a != nil && inMemoryType(reflect.TypeOf(a)) }

// writerContent is what an in-memory writer passed as an argument has collected.
func writerContent(a interface{}) (s string, ok bool) {
	switch w := a.(type) {
	case *bytes.Buffer:
		if w != nil {
			return string(w.Bytes()), true
		}
	case *strings.Builder:
		if w != nil {
			return w.String(), true
		}
	case *bufio.Writer:
		if w != nil {
			defer func() {
				if recover() != nil {
					s, ok = "", false
				}
			}()
			v := reflect.ValueOf(w).Elem()
			return string(v.FieldByName("buf").Bytes()[:v.FieldByName("n").Int()]), true
		}
	}
	return "", false
}

// --- generated calls ---

var (
	genMu     sync.Mutex // one generated call at a time
	genNested = unsafe.Pointer(new(int32))
	genHangs  int32
	genTotal  int64
	errDeep   = errors.New("gateprobe: generated call nests too deep")
	testT     = "testing"
)

// Gen calls the original again with changed arguments. value is the original as
// a function whose first argument is the receiver.
func (c *Call) Gen(value interface{}) {
	f := c.f
	if !f.gen || c.src != "real" || c.mute || !c.fresh {
		return
	}
	if atomic.LoadInt32(&genHangs) >= genMaxHangs || atomic.LoadInt64(&genTotal) > 40*int64(genBudget) {
		return
	}
	if atomic.LoadInt32(&f.genLeft) <= 0 || atomic.AddInt32(&f.genLeft, -1) < 0 {
		return
	}
	defer func() { recover() }() // a mistake in the probe must not reach the program
	fv := reflect.ValueOf(value)
	ft := fv.Type()
	if ft.NumIn() != len(c.args) {
		return
	}
	for i := 0; i < ft.NumIn(); i++ {
		t := ft.In(i)
		if t.Kind() == reflect.Slice {
			t = t.Elem()
		}
		if t.Kind() == reflect.Chan || t.Kind() == reflect.Func {
			atomic.StoreInt32(&f.genLeft, 0)
			return
		}
		if a := c.args[i]; a != nil {
			at := reflect.TypeOf(a)
			for at.Kind() == reflect.Ptr {
				at = at.Elem()
			}
			if at.PkgPath() == testT || at.Kind() == reflect.Chan || at.Kind() == reflect.Func {
				return
			}
		}
	}
	for i := 0; i < genPer; i++ {
		if atomic.LoadInt32(&f.genLeft) < 0 || atomic.LoadInt64(&f.genSpent) > int64(genBudget) {
			return
		}
		args, ok := c.vary(ft, i)
		if !ok {
			return
		}
		from := time.Now()
		if !c.generated(fv, args) {
			atomic.StoreInt32(&f.genLeft, -1)
			atomic.AddInt32(&genHangs, 1)
		}
		d := int64(time.Since(from))
		atomic.AddInt64(&f.genSpent, d)
		atomic.AddInt64(&genTotal, d)
	}
}

// vary builds the i-th argument list. It depends only on the function, the real
// input and i, so that both versions of the code see the same inputs.
func (c *Call) vary(ft reflect.Type, i int) ([]reflect.Value, bool) {
	sum := sha256.Sum256([]byte(c.f.name + "\x00" + c.k + "\x00" + strconv.Itoa(i)))
	g := &rng{}
	for _, b := range sum[:8] {
		g.x = g.x<<8 | uint64(b)
	}
	args := make([]reflect.Value, len(c.args))
	for j, a := range c.args {
		if a == nil {
			args[j] = reflect.Zero(ft.In(j))
		} else {
			args[j] = isolate(reflect.ValueOf(a))
		}
	}
	first := 0
	if c.f.recv {
		first = 1
	}
	n := len(args) - first
	changed := false
	if n > 0 {
		at := g.n(n)
		for t := 0; t < n && !changed; t++ { // the first one that can be changed
			j := first + (at+t)%n
			if v, ok := mutate(g, args[j], 0, false); ok {
				args[j], changed = v, true
			}
		}
		if changed && n > 1 && g.n(3) == 0 { // sometimes a second one
			j := first + g.n(n)
			if v, ok := mutate(g, args[j], 0, false); ok {
				args[j] = v
			}
		}
	}
	// A receiver is changed only when there is nothing else, and then only in
	// its exported fields: private ones have rules that callers cannot break.
	if !changed && first == 1 {
		args[0], changed = mutate(g, args[0], 0, true)
	}
	return args, changed
}

func (c *Call) generated(fv reflect.Value, args []reflect.Value) bool {
	genMu.Lock()
	defer genMu.Unlock()
	g := &Call{f: c.f, s: &c.f.genn, src: "gen"}
	if !g.s.admit() {
		return true
	}
	in := make([]interface{}, len(args))
	for i, a := range args {
		if a.IsValid() && a.CanInterface() {
			in[i] = a.Interface()
		}
	}
	g.In(in...)
	if g.mute || !g.fresh {
		return true
	}
	nested := new(int32)
	atomic.StorePointer(&genNested, unsafe.Pointer(nested))
	done := make(chan struct{})
	var results []reflect.Value
	var failure interface{}
	returned := false
	go func() {
		defer close(done) // also after runtime.Goexit
		defer func() { failure = recover() }()
		setLabels(genMark)
		if c.f.variadic {
			results = fv.CallSlice(args)
		} else {
			results = fv.Call(args)
		}
		returned = true
	}()
	limit := time.After(genTimeout)
	tick := time.NewTicker(50 * time.Millisecond)
	defer tick.Stop()
	for waiting := true; waiting; {
		select {
		case <-done:
			waiting = false
		case <-tick.C:
			checkHeap(c.f.name)
		case <-limit:
			go func() { // left behind: it must at least not eat the machine
				for {
					select {
					case <-done:
						return
					case <-time.After(50 * time.Millisecond):
						checkHeap(c.f.name)
					}
				}
			}()
			return false
		}
	}
	if returned {
		rs := make([]interface{}, len(results))
		for i, v := range results {
			if v.CanInterface() {
				rs[i] = v.Interface()
			}
		}
		g.Done(rs...)
	} else if failure != nil && failure != interface{}(errDeep) {
		g.panicked(failure)
	}
	return true
}

// checkHeap ends the process when a generated call allocates without limit,
// before the machine runs out of memory. Exit code 97.
func checkHeap(name string) {
	var m runtime.MemStats
	runtime.ReadMemStats(&m)
	if m.HeapAlloc > genMaxHeap {
		fmt.Fprintln(os.Stderr, "gateprobe: a generated call of "+name+" uses too much memory")
		os.Exit(97)
	}
}

type rng struct{ x uint64 }

func (g *rng) next() uint64 { // splitmix64
	g.x += 0x9e3779b97f4a7c15
	z := g.x
	z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9
	z = (z ^ (z >> 27)) * 0x94d049bb133111eb
	return z ^ (z >> 31)
}

func (g *rng) n(n int) int { return int(g.next() % uint64(n)) }

// ours says that a struct type is not from the standard library, or is a plain
// value type of it, so that copying it or changing its fields makes sense.
func ours(t reflect.Type) bool {
	switch p := t.PkgPath(); p {
	case "net/url", "image", "image/color":
		return true
	case "":
		return true
	default:
		return !stdlib(p)
	}
}

func stdlib(p string) bool {
	if i := strings.IndexByte(p, '/'); i >= 0 {
		p = p[:i]
	}
	if strings.Contains(p, ".") || p == "main" {
		return false
	}
	self := reflect.TypeOf(Fn{}).PkgPath()
	return p != strings.SplitN(self, "/", 2)[0]
}

// isolate copies the outer layer of an argument, so that a generated call does
// not change the program's own values: slices, maps, structs behind a pointer.
func isolate(v reflect.Value) reflect.Value {
	switch v.Kind() {
	case reflect.Slice, reflect.Map:
		c := reflect.New(v.Type()).Elem()
		c.Set(v)
		detach(c, 0)
		return c
	case reflect.Struct:
		c := reflect.New(v.Type()).Elem()
		c.Set(v)
		detach(c, 0)
		return c
	case reflect.Ptr:
		if v.IsNil() {
			return v
		}
		et := v.Type().Elem()
		s := specials[et]
		if et.Kind() == reflect.Struct && !ours(et) && s != bufferType && s != builderType && s != stringsReader && s != bytesReader {
			return v
		}
		c := reflect.New(et)
		c.Elem().Set(v.Elem())
		detach(c.Elem(), 0)
		if c.Type() != v.Type() {
			c = c.Convert(v.Type())
		}
		return c
	}
	return v
}

// detach gives an addressable copy its own slices and maps, one level deep, and
// fresh locks.
func detach(v reflect.Value, depth int) {
	switch v.Kind() {
	case reflect.Slice:
		if n := v.Len(); !v.IsNil() && n <= 1<<16 {
			c := reflect.MakeSlice(v.Type(), n, n)
			reflect.Copy(c, v)
			v.Set(c)
		}
	case reflect.Map:
		if !v.IsNil() && v.Len() <= maxMap {
			c := reflect.MakeMapWithSize(v.Type(), v.Len())
			for it := v.MapRange(); it.Next(); {
				c.SetMapIndex(it.Key(), it.Value())
			}
			v.Set(c)
		}
	case reflect.Struct:
		t := v.Type()
		switch {
		case t == mutexType || t == rwType:
			v.Set(reflect.Zero(t))
			return
		case t == reflect.TypeOf(sync.Pool{}):
			p := v.Addr().Interface().(*sync.Pool)
			fn := p.New
			v.Set(reflect.Zero(t))
			p.New = fn
			return
		case t.PkgPath() == "sync" || t.PkgPath() == "sync/atomic" || depth > 4:
			return
		case t == reflect.TypeOf(strings.Builder{}):
			s := v.Addr().Interface().(*strings.Builder).String()
			v.Set(reflect.Zero(t))
			v.Addr().Interface().(*strings.Builder).WriteString(s)
			return
		}
		for i := 0; i < t.NumField(); i++ {
			switch t.Field(i).Type.Kind() {
			case reflect.Slice, reflect.Map, reflect.Struct:
				detach(open(v.Field(i)), depth+1)
			}
		}
	}
}

// mutate returns a changed copy of v, or false when it has nothing to change.
// v itself is already a copy (isolate), except below its first layer.
func mutate(g *rng, v reflect.Value, depth int, exported bool) (reflect.Value, bool) {
	if !v.IsValid() || depth > 3 {
		return v, false
	}
	t := v.Type()
	n := reflect.New(t).Elem()
	switch t.Kind() {
	case reflect.String:
		n.SetString(g.str(v.String()))
	case reflect.Bool:
		n.SetBool(!v.Bool())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		x := v.Int()
		switch g.n(6) {
		case 0:
			x = 0
		case 1:
			x--
		case 2:
			x++
		case 3:
			x = -x
		case 4:
			x = 100003
		case 5:
			x += int64(g.n(20)) - 10
		}
		if n.OverflowInt(x) {
			x = 127
		}
		if x == v.Int() {
			if x++; n.OverflowInt(x) {
				x = 0
			}
		}
		n.SetInt(x)
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		x := v.Uint()
		switch g.n(5) {
		case 0:
			x = 0
		case 1:
			if x > 0 {
				x--
			}
		case 2:
			x++
		case 3:
			x = 100003
		case 4:
			x += uint64(g.n(20))
		}
		if n.OverflowUint(x) {
			x = 255
		}
		if x == v.Uint() {
			if x++; n.OverflowUint(x) {
				x = 0
			}
		}
		n.SetUint(x)
	case reflect.Float32, reflect.Float64:
		x := v.Float()
		switch g.n(8) {
		case 0:
			x = 0
		case 1:
			x = -x
		case 2:
			x += 0.5
		case 3:
			x *= 1000
		case 4:
			x--
		case 5:
			x /= 3
		case 6:
			x = math.NaN()
		case 7:
			x = math.Inf(1)
		}
		n.SetFloat(x)
	case reflect.Interface:
		if v.IsNil() {
			return v, false
		}
		e, ok := mutate(g, isolate(v.Elem()), depth+1, exported)
		if !ok {
			return v, false
		}
		n.Set(e)
	case reflect.Slice:
		if t.Elem().Kind() == reflect.Uint8 {
			n.SetBytes([]byte(g.str(string(v.Bytes()))))
			return n, true
		}
		l := v.Len()
		if l == 0 {
			return v, false
		}
		c := reflect.MakeSlice(t, l, l+1)
		reflect.Copy(c, v)
		i := g.n(l)
		switch g.n(5) {
		case 0:
			c = c.Slice(0, 0)
		case 1:
			c = reflect.AppendSlice(c.Slice(0, i), v.Slice(i+1, l))
		case 2:
			c = reflect.Append(c, v.Index(i))
		case 3:
			j := g.n(l)
			c.Index(i).Set(v.Index(j))
			c.Index(j).Set(v.Index(i))
		default:
			if e, ok := mutate(g, isolate(v.Index(i)), depth+1, exported); ok {
				c.Index(i).Set(e)
			} else {
				c = c.Slice(0, l-1)
			}
		}
		n.Set(c)
	case reflect.Map:
		l := v.Len()
		if l == 0 || l > maxMap {
			return v, false
		}
		r := &rd{}
		es, _ := r.snapshot(v)
		for i := range es {
			es[i].ks = r.sub(es[i].k, 0)
		}
		sort.SliceStable(es, func(i, j int) bool { return es[i].ks < es[j].ks })
		c := reflect.MakeMapWithSize(t, l)
		at := g.n(l)
		change := g.n(2) == 0
		for i, e := range es {
			if i != at {
				c.SetMapIndex(e.k, e.v)
			} else if change {
				if m, ok := mutate(g, isolate(e.v), depth+1, exported); ok {
					c.SetMapIndex(e.k, m)
				}
			}
		}
		n.Set(c)
	case reflect.Ptr:
		if v.IsNil() || (t.Elem().Kind() == reflect.Struct && !ours(t.Elem())) {
			return v, false
		}
		e, ok := mutate(g, v.Elem(), depth, exported)
		if !ok {
			return v, false
		}
		n.Set(reflect.New(t.Elem()).Convert(t))
		n.Elem().Set(e)
	case reflect.Struct:
		if t == reflect.TypeOf(time.Time{}) {
			x := v.Interface().(time.Time)
			switch g.n(4) {
			case 0:
				x = time.Time{}
			case 1:
				x = x.Add(24 * time.Hour)
			case 2:
				x = x.AddDate(-1, 0, 0)
			case 3:
				x = x.Add(-time.Hour)
			}
			n.Set(reflect.ValueOf(x))
			return n, true
		}
		if !ours(t) || t.NumField() == 0 {
			return v, false
		}
		n.Set(v)
		at := g.n(t.NumField())
		for k := 0; k < t.NumField(); k++ {
			i := (at + k) % t.NumField()
			f := t.Field(i)
			if exported && f.PkgPath != "" || f.Name == "_" {
				continue
			}
			switch f.Type.Kind() {
			case reflect.Interface, reflect.Ptr, reflect.Map, reflect.Slice:
				if f.Type.Kind() != reflect.Slice || f.Type.Elem().Kind() > reflect.Complex128 && f.Type.Elem().Kind() != reflect.String {
					continue // only basic data; shared structure stays as it is
				}
			}
			fv := open(n.Field(i))
			if e, ok := mutate(g, fv, depth+1, exported); ok {
				fv.Set(e)
				return n, true
			}
		}
		return v, false
	default:
		return v, false
	}
	return n, true
}

var odd = []string{"\u00e9", "\u65e5\u672c", "e\u0301", "\U0001F600", "\xff", "\u202e", "\x00", "\u0130"}

const punctuation = "\"'<>&\\{}[]()%$#:;,=|*?!~`@^+-_./"

func (g *rng) str(s string) string {
	at := g.n(len(s) + 1)
	insert := func(x string) string { return s[:at] + x + s[at:] }
	switch g.n(12) {
	case 0:
		if s != "" {
			return ""
		}
	case 1:
		if at < len(s) {
			return s[:at]
		}
	case 2:
		if at > 0 {
			return s[at:]
		}
	case 3:
		if s != "" && len(s) < 1<<16 {
			return s + s
		}
	case 4:
		return insert(odd[g.n(len(odd))])
	case 5, 6:
		b := []byte(s)
		for k := range b {
			i := (at + k) % len(b)
			if b[i] >= '0' && b[i] <= '9' {
				b[i] = '0' + (b[i]-'0'+1+byte(g.n(9)))%10
				return string(b)
			}
		}
	case 7:
		return insert([]string{" ", "\t", "\n", "  ", "\r\n"}[g.n(5)])
	case 8:
		return " " + s + "\n"
	case 9:
		if at < len(s) {
			return s[:at] + s[at+1:]
		}
	case 10:
		if x := strings.ToUpper(s); x != s {
			return x
		}
		if x := strings.ToLower(s); x != s {
			return x
		}
	}
	i := g.n(len(punctuation))
	return insert(punctuation[i : i+1])
}
