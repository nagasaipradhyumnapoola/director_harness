# Herdr's features in Octopus

What [Herdr](https://herdr.dev) has, from its documentation and source of December 2026, and where Octopus has it. Herdr lives in a terminal and Octopus in a window with chats, so the same need is often met in another way. "Not planned" says why.

## The user and several agents

| Herdr | Octopus |
| --- | --- |
| All agents of all projects with their state | Running, the island, `/agents/now` |
| Filter the list, and keep the filter | Running; kept since ADR-105 |
| Many kinds of agents, found by themselves | `octopus agents`, New agent |
| States from hooks instead of from the screen | Chats know their state; terminals have hooks (`octopus agents` commands) |
| Working, blocked, done, idle; done until it was seen | The same; what you saw in a chat is read in the inbox |
| Jump to the next agent that needs you | Ctrl Shift E |
| Notifications, sound, badge | The same, and on a paired phone |
| A notice inside the app while you look at another agent | In the corner, for a moment |
| Silence a part | By project, in the inbox |
| A click on the system's notification opens the agent | **Open.** The notification library has no such event on a desktop. The badge, the island and Ctrl Shift E lead there |
| Queue a message, send it now, stop | In each chat |
| Fork a conversation, resume an older one | In each chat, Sessions |
| Hand over to another kind of agent | Hand over |

## Agents that lead agents

| Herdr | Octopus |
| --- | --- |
| Start an agent with a prompt | `octopus chat new` |
| Send text, wait for a state, read what was said | `octopus chat say`, `wait`, `read` |
| Answer, stop, rename, close | `octopus chat reply`, `stop`, `rename`, `close` |
| List as JSON | `octopus chat list --json` |
| Names and the start of an id | The same; what fits two is refused |
| Subscribe to events | `octopus events --json`, and `/stream` of the API |
| Notify the user from a script | `octopus notify` |
| A line of its own on the agent's row | `octopus note` |
| A skill that teaches agents all this | `octopus skills guide`, [`skills/octopus`](../skills/octopus/SKILL.md) |
| Teams of an agent's own (tmux) | A stand-in for tmux: each member gets a tile (ADR-067) |
| Named values with a time to live on a row | `octopus note --set tests=12/40 --for 10m` |

## Work side by side

| Herdr | Octopus |
| --- | --- |
| Git worktrees for agents | Workspaces, with setup, copied files and landing |
| A workspace from a branch that is there | "Branch" under More options in New agent, `octopus workspace new NAME --branch B`, `octopus chat new --branch B` |
| Split, move, enlarge, several windows | The grid, tabs in a tile, windows |
| Layouts by name | "Named arrangements" in the menu of the grid. Columns and widths fit any project, who is where only its own |
| Work goes on when the window is closed; everything is back after a restart | The background server, sleep and wake |
| Search, links and dropped files in a terminal | The same |
| Saved commands | Quick Commands |
| Agents on machines over SSH, one list | Machines, Running; chats run on this computer only |
| WSL | The same |

## The program

| Herdr | Octopus |
| --- | --- |
| Settings in a file, own shortcuts, a palette | `settings.json`, Settings, Ctrl K |
| Plugins | The same, with rights the user grants |
| Plugins hear of events | **Open.** Which events a plugin may hear needs a decision of its own |
| Updates that wait for agents | "Update when they are done", asked when an update would end agents at work |
| Completion for shells | `octopus completions bash`, and zsh, fish, PowerShell, elvish |
| A light theme | **Open**, with the new design |
| Modes, prefix keys and exact pane sizes as in tmux; attach and detach; named sessions | Not planned: they are for work inside one terminal |
