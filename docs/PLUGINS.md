# Writing a plugin

A plugin is a folder with an `octopus-plugin.json`. It can add views, commands and terminal themes. [`examples/plugins/leftovers`](../examples/plugins/leftovers) does all three.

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

A field that Octopus does not know is refused, so that a page never misses something quietly.

## What a page can do

A page runs in a frame of its own. It cannot reach the app, its token or another plugin, and its policy allows no address but its own files. It loads files from the plugin's folder, and two files that Octopus adds beside it:

```html
<link rel="stylesheet" href="octopus.css" />
<script src="octopus.js"></script>
```

`octopus.css` gives the look of the app. `octopus.js` gives these calls, each a promise:

| Call | Gives | Needs |
|---|---|---|
| `octopus.project()` | `{ id, name }` | |
| `octopus.files.list(path)` | `[{ name, dir, size }]` | `files` |
| `octopus.files.read(path)` | the text of a file | `files` |
| `octopus.files.search(text)` | `{ found: [{ path, line, text }], more }` | `files` |
| `octopus.files.open(path, line)` | shows the file in Octopus | |
| `octopus.agents.list()` | `[{ name, state, task }]` | `agents` |
| `octopus.agents.start(task)` | offers the user a new agent with this task | |
| `octopus.store.get()`, `octopus.store.set(value)` | up to 100 KB of JSON for each project | |

Both files are found in the folder of the page, so a page in `web/` loads them the same way.

## Trying and giving it to others

`octopus plugins create my-plugin --kind view` (or `command`, `theme`) begins one in a new folder.

```sh
octopus plugins check path/to/plugin
octopus plugins add path/to/plugin
```

After a change, add it again. To give it to others, push the folder to a Git repository and tag it:

```sh
octopus plugins add https://example.com/ann/leftovers#v1.0.0
octopus plugins add https://example.com/ann/tools#v1.0.0:plugins/leftovers   # a folder in it
```

A plugin has at most 2000 files and 20 MB, and no links.

## Listing plugins in a catalog

A catalog is a Git repository with an `octopus-catalog.json` at its root. Who adds it finds its plugins in Settings by name, and hears of newer versions.

```json
{
  "name": "Acme",
  "plugins": [
    {
      "id": "leftovers",
      "name": "Leftovers",
      "description": "What was left to do in the code",
      "publisher": "Ann",
      "categories": ["review"],
      "source": { "url": "https://example.com/ann/tools", "folder": "plugins/leftovers" },
      "releases": [{ "version": "1.0.0", "commit": "<the whole commit>", "digest": "<of its files>" }]
    }
  ]
}
```

- `source` may leave out `url` when the plugin is in the catalog's own repository, and `folder` when it is at the root of its own.
- The newest release comes first. Older ones can stay: `octopus plugins add leftovers --version 0.9.0` takes one.
- Commit the plugin, then `octopus plugins release path/to/plugin` prints its `source` and `release` as they belong here. The digest is of the committed files, so changing them means a new release.
- `octopus plugins check` in the folder of the catalog says which entries nobody would see, and why.

A digest does not say that a plugin is good. It says that who installs it gets what the keeper of the catalog looked at.
