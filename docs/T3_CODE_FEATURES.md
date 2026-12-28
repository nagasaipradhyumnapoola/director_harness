# T3 Code's features in Octopus

What [T3 Code](https://github.com/pingdotgg/t3code) says of its composer and its threads in its user guide of December 2026, and where Octopus has it. Both are windows with chats, so most of it is the same thing under another name. "Not planned" says why.

## Writing a message

| T3 Code | Octopus |
| --- | --- |
| Files by dropping, pasting or choosing | The same, 50 to a message (ADR-102) |
| A paste of 32 KB and more becomes a file; Ctrl Shift V keeps it inline | The same |
| `@` files and threads, `#` pull requests | `@` files and chats, `#` issues and pull requests |
| `@` projects and models | A project is named with its folder; a model is what the chat goes on with |
| Drag a folder onto the message box | **Open.** A page in a browser is not told where a folder is |
| Markdown styled while it is typed | **Open** |
| Arrow up recalls what was sent | The same |
| Prompt stash with Ctrl S | The same, and `/stash` |
| Quote an answer, with a comment | Mark it and press Quote; the comment is written below it |
| Queue or steer; the other one with Ctrl Enter | The same; the keys that send are a choice |
| Edit the newest message that waits with Alt and the up arrow | The same |
| A suggested next prompt | **Open.** Claude Code tells one only after the turn, for a request more, and each turn would end later for it |
| Dictation on the computer itself | Ctrl Shift D |
| Read an answer aloud | With the voices of the computer; services and models to download are not offered |

## A conversation

| T3 Code | Octopus |
| --- | --- |
| Edit from here, keeping the files | The pencil beside a message; the old conversation is kept as closed |
| Edit from here, turning the files back too | **Open.** Versions of files are kept, and are put back one by one |
| `/fork`, `/compact`, `/usage` | The same where the agent offers it; "Make room" beside the ring once 70% is used |
| `/goal`: go on until something is true | RSI's persistent mode (ADR-104); an agent's own `/goal` works in its chat |
| Plan mode, questions, permission requests | The same |
| Subagents and side chats | What agents tell of them; side chats about a conversation |
| Find in the conversation | Ctrl F |
| Hand over to another agent | Hand over |

## Many threads

| T3 Code | Octopus |
| --- | --- |
| A thread in its own worktree | A workspace for each chat, landed with a merge |
| The same prompt to several models | New agent, with several chosen; what they made is compared |
| Send and start another in the background | Ctrl Shift O opens another beside it; both stay in sight |
| A list by who needs the user | Running |
| Snooze until a time, awake sooner with news | "Put it off" in Running |
| Settle and archive | Close; Ctrl Shift T and Sessions bring it back |
| Settle by itself after a week, or when its pull request is merged | Settings, Agents, "Close chats that are over": after a day to 30 days, when merged, or both. Off at first (ADR-106) |
| Groups of threads | Tabs in a tile; projects in the sidebar |
| A thread without a project | **Open** |
| Link a pull request to a thread | By the branch of its workspace |
| Search titles and what was said | Search in Sessions, Ctrl K |

## The program

| T3 Code | Octopus |
| --- | --- |
| Other machines, a phone | Machines over SSH, the paired phone |
| Diffs, comments on lines, source control | Review |
| A browser and previews | Page tiles, marks on a page |
| Scheduled tasks and workflows | Bots, schedules, the Orchestrator |
| Policy of an administrator | The same (ADR-057) |
| Threads that lead other threads | `octopus chat` (ADR-105) |
| Telemetry | Not planned: Octopus sends nothing home |
