# Data from the web

Use `table.web` (Tab > table > web) to show departures, weather, a schedule or scores from
a web address. The node asks for the address again and again and turns the answer into a
table. The show does not wait for it.

## A first table

1. Add `table.web` and enter the address in `url`. It has to start with `https://` or
   `http://` and lead to the data itself: JSON, CSV or plain text. A web page made for a
   browser arrives as its HTML source. To show such a page, see
   [A web page as a picture](screen.md#a-web-page-as-a-picture).
2. Set `every` to the seconds between two requests. Many services ask for a minute or more.
   0 asks once.
3. Look at the table in the viewer. For JSON, set `path` and `columns` as described below.

## Rows and columns from JSON

The table has a row of names, then a row per item of a list. Suppose the answer is:

```json
{"stop": "Central", "departures": [
  {"min": 3, "line": {"name": "U1"}},
  {"min": 7, "line": {"name": "S2"}}
]}
```

- **`path`** says where the list is: `departures`. Keys are joined by dots. A number picks a
  place in a list, counted from 0: `departures.0.line`. An empty `path` takes the whole answer.
- **`columns`** picks the columns and their order: `line.name min`. Separate them by spaces, or
  by commas when a name holds a space. Leave it empty to get every value there is.

With these two settings the table is:

| line.name | min |
|---|---|
| U1 | 3 |
| S2 | 7 |

`true` and `false` become 1 and 0. A missing value is an empty cell. When `path` is wrong, the
error names the keys that are there.

## Showing it

- **Text.** Bind `text` of a `tex.text` to a cell. Rows and columns count from 0, so the first
  line's name is row 1, column 0:

      penumbra-cli ctl node.bind '{"param": "/text1.text", "from": "/web1", "cell": {"row": 1, "col": 0}}'

  For texts of unknown length, set `fit` to `wrap_size`: each one gets the largest size at which
  it fits `box`.

- **Numbers.** Connect the table to `chan.from_table`. Each column of numbers becomes a channel
  that can drive any parameter.
- **Everything else.** Connect the table to a `script.python` to sort, filter or join it.

## When the web is away

The table keeps the last answer, and the node shows a warning with the reason. It asks again
within 30 seconds. The output `state` has two channels:

- `ok` is 1 while the last request worked, else 0. Bind the `index` of a `tex.switch` to it
  to show another picture meanwhile.
- `rows` is the number of rows, the names included.

After a restart of penumbra the table is empty until the first answer arrives.

## Keys and buttons

- **A service that wants a key.** Enter it in `headers`, one `Name: value` per line, such as
  `Authorization: Bearer abc`. The project file stores the key as readable text, so take it
  out before you share the project. With headers set, the node follows no redirect, so that
  no key reaches another server. The error names the address it was sent on to.
- **Ask at once.** Bind `trigger` to a `chan.button`. Every press asks once more.

## Limits

- An answer may have 8 MB. JSON gives up to 4096 rows and 256 columns, and about a million
  cells in all.
- `timeout` ends a request after 15 seconds. You can raise it to 120.
- The node only reads. It cannot send a form or log in on a page.
- It asks from the moment something first uses its table until you delete or change the node.
- The requests are made by the program `curl`. Windows 10, Windows 11 and macOS include it. On
  Linux install the package `curl` if the node says it is missing.
