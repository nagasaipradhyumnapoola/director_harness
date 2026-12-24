const el = (id) => document.getElementById(id);

function row({ path, line, text }) {
  const li = document.createElement("li");
  const what = document.createElement("div");
  const where = document.createElement("span");
  const note = document.createElement("code");
  // As text: it comes from the project's files.
  where.textContent = `${path}:${line}`;
  where.className = "quiet";
  note.textContent = text.trim();
  what.append(note, where);
  const open = document.createElement("button");
  open.className = "quiet";
  open.textContent = "Open";
  open.onclick = () => director.files.open(path, line);
  const give = document.createElement("button");
  give.textContent = "Give to an agent";
  give.onclick = () =>
    director.agents.start(`Do what this note in ${path}, line ${line}, asks for, and remove the note:\n\n${text.trim()}`);
  li.append(what, open, give);
  return li;
}

async function look() {
  const which = el("which").value;
  await director.store.set({ which });
  el("said").textContent = "Looking";
  try {
    const { found, more } = await director.files.search(which);
    const notes = found.filter((f) => f.line !== undefined);
    el("notes").replaceChildren(...notes.map(row));
    el("said").textContent = notes.length ? (more ? "There are more than are shown." : "") : `No ${which} in this project.`;
  } catch (e) {
    el("said").textContent = e.message;
  }
}

el("which").onchange = look;
el("again").onclick = look;
const { name } = await director.project();
el("title").textContent = `Leftovers in ${name}`;
el("which").value = (await director.store.get())?.which ?? "TODO";
await look();
