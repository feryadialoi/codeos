# 14. Databases

In this tutorial you will learn how to connect CodeOS to PostgreSQL, MySQL, SQLite and MongoDB, run queries from a file, read the results, and browse tables and collections.

## 1. Install the database clients

CodeOS runs queries through each database's own command line client. Install the ones you need:

| Database | Client |
|---|---|
| PostgreSQL | `psql` |
| MySQL | `mysql` |
| SQLite | `sqlite3` |
| MongoDB | `mongosh` |

The same connection URLs and logins that work for these clients work in CodeOS.

## 2. Add a connection

There are two places for connections.

**In config.toml.** Open `~/.config/codeos/config.toml` and add one `[db.<name>]` table per connection:

```toml
[db.local]
url = "postgres://me@localhost:5432/app"

[db.notes]
url = "sqlite:notes.db"

[db.mongo]
url = "mongodb://localhost:27017/app"
```

URLs that start with `postgres://` or `postgresql://` are PostgreSQL, `mysql://` or `mariadb://` are MySQL, `sqlite:` (or a path ending in `.db`, `.sqlite`, `.sqlite3`) is SQLite, and `mongodb://` or `mongodb+srv://` is MongoDB. A SQLite path is relative to the project.

**In the project's `.env`.** CodeOS also reads these keys from the `.env` file in the project's top folder:

```sh
DATABASE_URL=postgres://me@localhost:5432/app
MONGODB_URI=mongodb://localhost:27017/app
```

`DATABASE_URL` becomes a connection named `.env`. `MONGODB_URI` (or `MONGO_URI`, `MONGO_URL`) becomes one named `.env mongodb`.

When CodeOS shows a URL, the password is hidden as `***`.

## 3. Run a SQL statement

1. Make a file `queries.sql`:

   ```sql
   -- every user
   SELECT id, email, created_at
   FROM users
   ORDER BY created_at DESC;

   SELECT count(*) FROM orders WHERE total > 100;
   ```

2. You see `▶ Run` on each statement.
3. Put the cursor in the first statement and press `Space t` (vim) or `F7` (default). You can also click `▶ Run`.
4. The lens shows `… running`. When the query ends, the result opens beside the file as a table, with its row count and time.
5. The lens then shows `✓ 12 rows` in green, or `✗ error` in red.

To run only part of a statement, or several statements at once, select the text first (`v` or `V` in vim mode), then press `Space t` (or `F7`). The selection runs instead of the statement.

A query may run for 60 seconds at most. It runs on a background thread, so you can keep editing.

## 4. Choose the connection

- With one connection for the file's kind of database, it is used.
- With more than one, CodeOS asks the first time you run a statement. Pick one and press `Enter`. The statement runs, and the same connection is used for the next ones.
- To change it later, open the Command Palette (`Space Space` in vim, `Cmd+Shift+P` or `F1` with default keys) and run **Database: Choose Connection...**. The current one is marked.

A `.sql` file is offered the SQL connections. A MongoDB playground is offered the MongoDB connections.

## 5. Read the result table

The result tab is titled `Result #1`, `Result #2`, and so on. It uses the same table view as CSV files (see [Markdown and CSV](12-markdown-and-csv.md)): columns aligned, numbers to the right, the header row pinned. Move with the usual keys.

## 6. Browse tables

1. Open the Command Palette and run **Database: Browse**.
2. Pick a connection and press `Enter`.
3. You see the connection's tables.
4. Press `Enter` on a table to see its first 100 rows.
5. Press `Tab` on a table, or press `Esc` and then `d`, to see its columns (type, null, default) and its indexes.

## 7. Get SQL errors and completion as you type

PostgreSQL's language server shows syntax errors in `.sql` files as you type. Install it:

```sh
codeos lsp install sql
```

To also complete table and column names and show a table's columns on hover, tell the server about your database. Run this in the project and fill in the connection in the file it makes:

```sh
postgres-language-server init
```

This makes `postgres-language-server.jsonc` in the project.

## 8. Run MongoDB queries in a playground

A `.mongodb.js` (or `.mongodb`) file is a playground, as in VS Code's MongoDB extension. It holds mongosh code.

1. Add a MongoDB connection (step 2).
2. Make a file `orders.mongodb.js`:

   ```js
   db.orders.find({ status: "open" }).sort({ total: -1 })

   const o = db.orders.findOne()
   db.orders.find({ total: { $gt: o.total } })

   db.orders.aggregate([
     { $group: { _id: "$status", count: { $sum: 1 } } }
   ])
   ```

3. You see `▶ Run` on each block. A block is the lines up to a blank line.
4. Put the cursor in the second block and press `Space t` (vim) or `F7` (default).
5. The block runs as one. Its last statement is the result, so `o` from the first line is used in the second line.
6. The result opens beside the file as a table:
   - One column per field.
   - ObjectIds and dates are readable.
   - Nested documents show as JSON.
   - At most 100 documents from a cursor.

## 9. Browse collections

1. Run **Database: Browse** and pick a MongoDB connection.
2. You see the collections.
3. Press `Enter` on a collection to see its first 100 documents.
4. Press `Tab` (or `Esc`, then `d`) to see the fields found in those documents with their types, and the indexes.

## Keys in this tutorial

| Vim key | Default key | Action |
|---|---|---|
| `Space t` | `F7` | Run the statement or block under the cursor, or the selection (or click `▶ Run`) |
| `v`, `V` | | Select text to run only that |
| `Space Space` | `Cmd+Shift+P`, `F1` | Command Palette (Database: Choose Connection..., Database: Browse) |
| `Enter` | `Enter` | In Browse: show the first 100 rows or documents |
| `Tab`, or `Esc` then `d` | `Tab` | In Browse: show columns (or fields) and indexes |
