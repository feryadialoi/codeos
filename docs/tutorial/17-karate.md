# 17. Karate

In this tutorial you will learn how to work with Karate `.feature` files in CodeOS: follow paths and variables with the built-in Karate language server, get completion and diagnostics, and run scenarios.

## 1. Make an example Maven project

1. Make this layout:

   ```text
   karate-demo/
   ├── pom.xml
   └── src/test/java/
       ├── karate-config.js
       └── api/
           ├── ApiTest.java
           ├── common/
           │   └── auth.feature
           └── users/
               └── users.feature
   ```

2. `pom.xml`:

   ```xml
   <project xmlns="http://maven.apache.org/POM/4.0.0">
     <modelVersion>4.0.0</modelVersion>
     <groupId>demo</groupId>
     <artifactId>karate-demo</artifactId>
     <version>1.0.0</version>

     <properties>
       <maven.compiler.release>17</maven.compiler.release>
       <project.build.sourceEncoding>UTF-8</project.build.sourceEncoding>
     </properties>

     <dependencies>
       <dependency>
         <groupId>io.karatelabs</groupId>
         <artifactId>karate-junit5</artifactId>
         <version>1.5.0</version>
         <scope>test</scope>
       </dependency>
     </dependencies>

     <build>
       <testResources>
         <testResource>
           <directory>src/test/java</directory>
           <excludes>
             <exclude>**/*.java</exclude>
           </excludes>
         </testResource>
       </testResources>
       <plugins>
         <plugin>
           <groupId>org.apache.maven.plugins</groupId>
           <artifactId>maven-surefire-plugin</artifactId>
           <version>3.2.5</version>
         </plugin>
       </plugins>
     </build>
   </project>
   ```

3. `src/test/java/karate-config.js`:

   ```js
   function fn() {
     var config = {
       baseUrl: 'https://dummyjson.com',
       username: 'emilys',
       password: 'emilyspass'
     };
     return config;
   }
   ```

4. `src/test/java/api/ApiTest.java`, the runner class:

   ```java
   package api;

   import com.intuit.karate.junit5.Karate;

   class ApiTest {

       @Karate.Test
       Karate all() {
           return Karate.run().relativeTo(getClass());
       }
   }
   ```

5. `src/test/java/api/common/auth.feature`:

   ```gherkin
   Feature: Auth helpers

     @login
     Scenario: log in
       Given url baseUrl
       And path 'auth/login'
       And request { username: '#(username)', password: '#(password)' }
       When method post
       Then status 200
       * def token = response.accessToken
   ```

6. `src/test/java/api/users/users.feature`:

   ```gherkin
   Feature: Users

     Background:
       * def auth = call read('classpath:api/common/auth.feature@login')
       * header Authorization = 'Bearer ' + auth.token

     Scenario: read the logged-in user
       Given url baseUrl
       And path 'auth/me'
       When method get
       Then status 200
       And match response.username == username

     Scenario: list users
       Given url baseUrl
       And path 'users'
       And param limit = 5
       When method get
       Then status 200
       And match response.users == '#[5]'
   ```

7. Open the project:

   ```sh
   codeos karate-demo
   ```

The example API is `https://dummyjson.com`. Change `baseUrl`, `username` and `password` in `karate-config.js` for your own API.

## 2. Look at a feature file

Open `users.feature` with `Space p` (vim) or `Cmd+P` (default). You see:

- Headings (`Feature:`, `Background:`, `Scenario:`), tags and step keywords in their own colors.
- Karate verbs (`def`, `match`, `url`, `path`, `method` ...) colored, and their JavaScript and JSON values colored as expressions.
- `▶ Run` after each scenario heading.

Karate scenarios have no `⏵ Debug`. Only `▶ Run`.

## 3. The Karate language server

Karate has no language server of its own, so one is built into CodeOS: `codeos karate-server`. It starts by itself when you open a `.feature` file. You do not install anything.

It finds the project as the nearest folder with `pom.xml`, `build.gradle` or `build.gradle.kts` (else the nearest git repository). `classpath:` paths are looked up in `src/test/java`, `src/test/resources`, `src/main/resources` and `src/main/java`.

## 4. Go to Definition of a path

1. In `users.feature`, put the cursor inside `'classpath:api/common/auth.feature@login'`.
2. Press `gd` (vim) or `F12` (default).
3. `auth.feature` opens at the scenario tagged `@login`.
4. Press `Shift+Tab` (vim) to go back.

The same works for:

| Path | Where it is looked up |
|---|---|
| `read('classpath:api/common/auth.feature')` | The classpath folders |
| `call read('auth.feature@login')` | Relative to the current file's folder |
| `read('this:user.json')` | The current file's folder |
| `read('file:data/user.json')` | The project folder (or an absolute path) |

It works in `read`, `readAsString`, `call`, `callonce` and `callSingle` (also `karate.call(...)`). With a `@tag` after `.feature`, the file opens at the tagged scenario.

## 5. Go to Definition of a variable or a config key

1. In `users.feature`, put the cursor on `auth` in `auth.token` and press `gd` (or `F12`). The cursor goes to `* def auth = ...`. This works for every variable a step sets (`def`, `set`, `json`, `table` and the like) and for the columns of an `Examples:` table.
2. Put the cursor on `baseUrl` in `Given url baseUrl` and press `gd` (or `F12`). `karate-config.js` opens at `baseUrl: 'https://dummyjson.com'`. Keys written as `name: ...` or `config.name = ...` are found.

## 6. Hover

1. Put the cursor on the path in `call read('classpath:api/common/auth.feature@login')`.
2. Press `K` (vim) or `F9` (default).
3. You see the file's path in the project, the feature title (`Feature: Auth helpers`), and its scenarios. With a tag, only the tagged scenarios are listed.

Hover on a variable shows the line that sets it. Hover on a name Karate sets (such as `response`) says it is set by Karate.

## 7. Completion

Completion opens as you type. In default mode `Ctrl+Space` also opens it.

1. On a new step line, in Insert mode, type `* d`. You see Karate's verbs that start with `d`, such as `def`. With nothing typed after `* `, `Ctrl+Space` lists them all: `def`, `match`, `url`, `path`, `method`, `status` ...
2. In a step, type the start of a name. You see the file's variables, the keys from `karate-config.js`, and Karate's own names.
3. Type `* def user = read('` and you see the files and folders next to the current file. Type `classpath:` inside the quotes to see the classpath folders. Folders end with `/`. Files that Karate reads (`.feature`, `.json`, `.js`, `.csv`, `.yaml`, `.txt`, `.xml` and more) are offered.
4. Type `call read('classpath:api/common/auth.feature@` and you see the tags of that file, such as `login`.

Accept an item with `Enter` or `Tab`.

## 8. Diagnostics

The server checks every path in a read or a call:

| Problem | Severity | Message |
|---|---|---|
| The file is not there | Error | `Not found: classpath:api/common/nope.feature` |
| The file has no scenario with that tag | Warning | `No scenario tagged @logon in classpath:api/common/auth.feature` |

Try it: change `@login` to `@logon` in `users.feature`. You see a warning under the path. Press `gl` (vim) to read it, `]d` and `[d` to move between problems, or `Space x` (vim) / `F8` (default) for all problems. Change it back.

Paths built at run time (with `#(...)`, `${...}`, or joined with `+`) are not checked.

## 9. Find who calls a feature

1. Open `auth.feature`.
2. Put the cursor on the `Feature:` line.
3. Press `gr` (vim) or `Shift+F12` (default).
4. You see every place in the project that reads or calls this file, in `.feature`, JavaScript and Java files. `users.feature` is in the list.

On a variable, `gr` (or `Shift+F12`) lists its uses in the current file.

## 10. Run a scenario

1. In `users.feature`, put the cursor in `Scenario: list users`.
2. Press `Space t` (vim) or `F7` (default). You can also click `▶ Run`.
3. The Test Results panel opens. CodeOS finds the runner class (`ApiTest`, a JUnit test with `@Karate.Test` or a call to `Runner.path(...)`) and runs:

   ```sh
   mvn -q test -Dtest=ApiTest -Dsurefire.failIfNoSpecifiedTests=false -Dkarate.options='src/test/java/api/users/users.feature:14'
   ```

   `:14` is the line of the scenario heading. With a `mvnw` file in the project, `./mvnw` runs instead of `mvn`.
4. Press `Space T` (vim) or `Shift+F7` (default) to run the whole file. A whole file keeps the runner's own tags (such as `~@ignore`).
5. Press `Space !` (vim) or `Ctrl+F7` (default) to run the last run again.

In a `Scenario Outline`, every row of `Examples:` runs.

Without a `pom.xml`, CodeOS runs the `karate` command on the file (`karate 'users.feature:14'`), if it is on your PATH.

From a shell, `codeos test src/test/java/api/users/users.feature` runs the file and prints PASSED or FAILED.

## Keys in this tutorial

| Vim key | Default key | Action |
|---|---|---|
| `Space p` | `Cmd+P` | Go to File |
| `gd` | `F12` | Go to Definition (path, variable, config key) |
| `Shift+Tab` | | Back to where you were |
| `K` | `F9` | Hover |
| typing (Insert mode) | typing, `Ctrl+Space` | Completion |
| `gr` | `Shift+F12` | Find All References (callers on the `Feature:` line) |
| `gl`, `]d`, `[d` | | Line diagnostics, next and previous problem |
| `Space x` | `F8` | Problems |
| `Space t` | `F7` | Run the scenario at the cursor |
| `Space T` | `Shift+F7` | Run the file |
| `Space !` | `Ctrl+F7` | Rerun the last run |
