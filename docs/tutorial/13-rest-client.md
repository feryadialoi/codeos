# 13. REST client

In this tutorial you will learn how to write HTTP requests in `.http` and `.rest` files, send them from the editor, use variables and environments, and read the response.

## 1. Make a request file

CodeOS reads the JetBrains and VS Code REST Client format. Make a file `api.http` in your project:

```http
### Get one post
GET https://jsonplaceholder.typicode.com/posts/1
Accept: application/json

### Make a post
POST https://jsonplaceholder.typicode.com/posts
Content-Type: application/json

{
  "title": "hello",
  "body": "from CodeOS",
  "userId": 1
}
```

The rules of the format:

- `###` starts a new request. Text after `###` is a comment.
- The first line of a request is `METHOD url`, with an optional `HTTP/1.1` at the end. A bare URL is a `GET`.
- Headers come next, one per line.
- A blank line, then the body.
- Lines that start with `#` or `//` are comments.

Save the file. Requests can only be sent from a saved `.http` or `.rest` file.

## 2. Send a request

You see `▶ Send` after each request line.

1. Put the cursor anywhere in the first request.
2. Press `Space t` (vim) or `F7` (default). You can also click `▶ Send`.
3. The request goes out on a background thread, so the editor does not wait. The lens shows `… sending`.
4. The response opens in a split beside the file.

The lens then shows the result: `✓ 200` in green for a status below 400, `✗ 404` in red for an error status, or `✗ failed` when the request could not be sent. A request may take 30 seconds at most, connecting included.

## 3. Read the response

The response view shows, from top to bottom:

1. The status line, with the time and the size.
2. The headers.
3. A blank line, then the body.

A JSON body is pretty-printed and colored. An HTML or XML body is printed with one tag per line, indented, and colored. The status bar also shows the status and time, for example `GET https://...: 200 OK in 143 ms`.

## 4. Use file variables

Put `@name = value` lines in the file and use them as `{{name}}`:

```http
@host = https://jsonplaceholder.typicode.com
@postId = 1

### Get one post
GET {{host}}/posts/{{postId}}
```

Send it with `Space t` (or `F7`). The variables are filled in before the request goes out.

## 5. Use dynamic variables

These values are made new each time you send:

| Variable | Value |
|---|---|
| `{{$uuid}}` | A random UUID |
| `{{$timestamp}}` | Seconds since 1970 |
| `{{$isoTimestamp}}` | The current time in ISO 8601, UTC |
| `{{$randomInt}}` | A random number from 0 to 1000; `{{$randomInt 1 10}}` gives one from 1 to 10 |
| `{{$processEnv NAME}}` | The environment variable `NAME` of the shell CodeOS started from |

Example:

```http
### Create with a new id
POST {{host}}/posts
Content-Type: application/json
X-Request-Id: {{$uuid}}

{ "title": "made at {{$timestamp}}" }
```

## 6. Send a file as the body

A body of one line `< ./file.json` sends that file. The path is relative to the `.http` file.

```http
### Post a body from a file
POST {{host}}/posts
Content-Type: application/json

< ./post.json
```

## 7. Use environments

1. Make `http-client.env.json` next to your `.http` file, or in a folder above it inside the project:

   ```json
   {
     "$shared": { "version": "v1" },
     "dev":  { "host": "http://localhost:8080" },
     "prod": { "host": "https://api.example.com" }
   }
   ```

2. Put secrets in `http-client.private.env.json` in the same folder, with the same environment names. Keep that file out of git.

   ```json
   {
     "dev": { "token": "dev-secret" }
   }
   ```

3. Open the Command Palette (`Space Space` in vim, `Cmd+Shift+P` or `F1` with default keys) and run **HTTP: Select Environment...**.
4. You see each environment with its number of variables. Choose `dev` and press `Enter`.
5. Use the variables in requests:

   ```http
   ### Who am I
   GET {{host}}/{{version}}/me
   Authorization: Bearer {{token}}
   ```

Values in `$shared` are in every environment. When the file has only one environment, it is used without choosing. A variable written in the `.http` file (`@name = value`) wins over the environment.

## 8. Use a value from an earlier response

1. Give a request a name with `# @name`:

   ```http
   ### Log in
   # @name login
   POST {{host}}/login
   Content-Type: application/json

   { "user": "demo", "password": "secret" }

   ### Use the token
   GET {{host}}/orders
   Authorization: Bearer {{login.response.body.$.token}}
   ```

2. Send the `login` request first with `Space t` (or `F7`).
3. Move the cursor to the second request and send it. `{{login.response.body.$.token}}` is filled in from the last response of `login`.

The part after `response.` can be:

| Form | Value |
|---|---|
| `body` | The whole body |
| `body.$.a.b[0]` | A value inside a JSON body (a small JSONPath: `.key`, `['key']`, `[0]`) |
| `headers.Content-Type` | A response header |

If you send the second request before `login`, the status bar says to send the request named `login` first.

## Keys in this tutorial

| Vim key | Default key | Action |
|---|---|---|
| `Space t` | `F7` | Send the request under the cursor (or click `▶ Send`) |
| `Space Space` | `Cmd+Shift+P`, `F1` | Command Palette (for HTTP: Select Environment...) |
