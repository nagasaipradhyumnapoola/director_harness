# Writing a plugin

A plugin is a folder with a `director-plugin.json`. It can add views, commands and terminal themes. [`examples/plugins/leftovers`](../examples/plugins/leftovers) does all three.

```json
{
  "id": "leftovers",
  "name": "Leftovers",
  "version": "1.0.0",
  "description": "Lists the TODO and FIXME notes in a project.",
  "publisher": "Ann",
  "views": [{ "id": "notes", "name": "Leftovers", "page": "index.html" }],
  "commands": [
    { "name": "Clean up leftovers", "task": "Go through the TODO notes in this project." },
    { "name": "Count leftovers", "run": "git grep -c TODO" }
  ],
  "themes": ["ink.conf"],
  "may": ["files"]
}
```

- **`views`** are web pages in the folder. Each one is in the menu More and in the search.
- **`commands`** are in the search. Each has a `task` (offers a new agent with it) or a `run` (offers a command line for a terminal). The user always sees the task or the command line before anything starts.
- **`themes`** are theme files of Ghostty or Warp, for terminals.
- **`may`** is what the pages may ask for: `files` (read the project's files) and `agents` (see who works on it). The user sees this before installing.

A field that Director does not know is refused, so that a page never misses something quietly.

## What a page can do

A page runs in a frame of its own. It cannot reach the app, its token or another plugin, and its policy allows no address but its own files. It loads files from the plugin's folder, and two files that Director adds beside it:

```html
<link rel="stylesheet" href="director.css" />
<script src="director.js"></script>
```

`director.css` gives the look of the app. `director.js` gives these calls, each a promise:

| Call | Gives | Needs |
|---|---|---|
| `director.project()` | `{ id, name }` | |
| `director.files.list(path)` | `[{ name, dir, size }]` | `files` |
| `director.files.read(path)` | the text of a file | `files` |
| `director.files.search(text)` | `{ found: [{ path, line, text }], more }` | `files` |
| `director.files.open(path, line)` | shows the file in Director | |
| `director.agents.list()` | `[{ name, state, task }]` | `agents` |
| `director.agents.start(task)` | offers the user a new agent with this task | |
| `director.store.get()`, `director.store.set(value)` | up to 100 KB of JSON for each project | |

Both files are found in the folder of the page, so a page in `web/` loads them the same way.

## Trying and giving it to others

```sh
director plugins check path/to/plugin
director plugins add path/to/plugin
```

After a change, add it again. To give it to others, push the folder to a Git repository and tag it:

```sh
director plugins add https://example.com/ann/leftovers#v1.0.0
director plugins add https://example.com/ann/tools#v1.0.0:plugins/leftovers   # a folder in it
```

A plugin has at most 2000 files and 20 MB, and no links.
