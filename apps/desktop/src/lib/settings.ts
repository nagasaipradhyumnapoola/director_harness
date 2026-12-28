/** Every setting there is, by what one wants to do (row O-J03). A setting
 *  that is made where it is used stays there, and the page leads to it. */

/** Where else in the app settings are. */
export type Place =
  | "new"
  | "agents"
  | "files"
  | "bots"
  | "cloud"
  | "environment"
  | "inbox"
  | "providers"
  | "mcp"
  | "usage"
  | "resources"
  | "secrets"
  | "report";

export type Setting = {
  id: string;
  name: string;
  about: string;
  /** What else somebody may call it. */
  words?: string;
  /** Where it is, when not on the page itself. */
  at?: Place;
};
export type Section = { id: string; name: string; settings: Setting[] };

export const SECTIONS: Section[] = [
  {
    id: "app",
    name: "This app",
    settings: [
      {
        id: "language",
        name: "Language",
        about: "What agents, programs and Octopus itself report stays as they say it.",
        words: "translation interface english español idioma lengua langue sprache lingua língua taal dil язык 语言 語言 言語 언어",
      },
      {
        id: "island",
        name: "Status island over other apps",
        about: "The black capsule at the top of the screen that shows how agents do.",
        words: "overlay always on top capsule notch",
      },
      {
        id: "awake",
        name: "Keep this computer awake",
        about: "Only while an agent works. Closing the lid still puts it to sleep.",
        words: "sleep suspend caffeine power screen display lock standby",
      },
      {
        id: "closing",
        name: "When the main window is closed",
        about: "Agents can go on without it. Octopus is then in the tray, or in the Dock.",
        words: "minimize minimise tray quit exit background hide",
      },
      {
        id: "updates",
        name: "Updates",
        about: "Which new versions of Octopus it tells you of.",
        words: "upgrade version release candidate beta automatic newest",
      },
      {
        id: "report",
        name: "Report a problem",
        about: "Collects what went wrong, without your names and keys.",
        words: "help support bug logs version",
        at: "report",
      },
      {
        id: "file",
        name: "Settings file",
        about: "Most of these choices as text, to keep with your dotfiles or to share between computers.",
        words: "settings.json portable sync export import backup dotfiles json",
      },
    ],
  },
  {
    id: "terminals",
    name: "Terminals",
    settings: [
      {
        id: "look",
        name: "How terminals look",
        about: "For every terminal on this computer, at once.",
        words: "theme colours colors font text size contrast appearance ghostty warp dark",
      },
      {
        id: "first",
        name: "Shortcuts in terminals",
        about: "Who gets a key that both know. Those with Ctrl and Shift are always Octopus's.",
        words: "keyboard keys priority tmux vim emacs readline",
      },
      {
        id: "guess",
        name: "Show typing on other machines at once",
        about: "Before the machine answers, underlined until it did. Never a password.",
        words: "predictive local echo latency lag slow ssh remote mosh",
      },
      {
        id: "sleep",
        name: "Put waiting agents to sleep",
        about: "After how long, to free their memory.",
        words: "hibernate hibernation idle ram",
        at: "resources",
      },
      {
        id: "shell",
        name: "Shell and memory limit",
        about: "Chosen for each terminal as it is opened. The shell is kept for the next one.",
        words: "powershell bash cmd wsl administrator sudo ram",
        at: "new",
      },
    ],
  },
  {
    id: "browser",
    name: "Browser",
    settings: [
      {
        id: "links",
        name: "Links in terminals, chats and files",
        about: "Where they open. A page of this computer is most often one you are working on.",
        words: "url web page open localhost external system default",
      },
      {
        id: "pages",
        name: "Put unused pages to sleep",
        about: "They give their memory back and come again where they were.",
        words: "memory saver ram tabs hibernate idle",
      },
      {
        id: "profiles",
        name: "Profiles and cookies",
        about: "Each has its own sign-ins. New pages get one of them.",
        words: "accounts login sign in session import chrome edge firefox",
      },
    ],
  },
  {
    id: "agents",
    name: "Agents",
    settings: [
      {
        id: "how",
        name: "Model, account and what an agent may do",
        about: "Chosen as an agent is started, and kept for the next one of its kind.",
        words: "permissions yolo sandbox default codex claude gemini server wsl team",
        at: "new",
      },
      {
        id: "send",
        name: "Send messages with",
        about: "In chats. The other keys begin a new line.",
        words: "enter return ctrl shift newline keyboard composer",
      },
      {
        id: "settle",
        name: "Close chats that are over",
        about: "They stay under what you closed, and their workspaces stay. One you open again is left alone.",
        words: "settle archive tidy clean up old quiet days merged pull request",
      },
      {
        id: "chats",
        name: "How chats look",
        about: "The text of every chat, and how wide its lines are.",
        words: "font size letters width contrast typeface terminal readable",
      },
      {
        id: "apps",
        name: "Other apps and phones",
        about: "What agents may use on this computer, by project.",
        words: "computer use permission accessibility allow windows emulator android iphone simulator",
      },
      {
        id: "providers",
        name: "Providers and keys",
        about: "The models Octopus itself works with.",
        words: "api key anthropic openai ollama lm studio local model",
        at: "providers",
      },
      {
        id: "accounts",
        name: "Accounts and limits",
        about: "Which account an agent starts as, and whether chats go on as the next one at a limit.",
        words: "switch plan subscription quota usage balance login sign in second",
        at: "usage",
      },
      {
        id: "mcp",
        name: "MCP servers",
        about: "Tools that every agent gets.",
        words: "tools connectors sign in",
        at: "mcp",
      },
      {
        id: "secrets",
        name: "Secrets",
        about: "Values the project's commands get, by name.",
        words: "environment variables password token",
        at: "secrets",
      },
      {
        id: "team",
        name: "Orchestrator and RSI",
        about: "Their models, checks and limits are in the menu of their tiles.",
        words: "workers budget goal measure cycle",
        at: "agents",
      },
      {
        id: "bots",
        name: "Bots, schedules and chat services",
        about: "Who answers in Telegram, Slack or Discord, and what runs by the clock.",
        words: "automation webhook cron",
        at: "bots",
      },
    ],
  },
  {
    id: "telling",
    name: "Notifications",
    settings: [
      {
        id: "notify",
        name: "What you are told, and with a sound",
        about: "In the Inbox, under Notify me. A project can be made silent there too.",
        words: "notifications alerts mute quiet badge ping",
        at: "inbox",
      },
    ],
  },
  {
    id: "files",
    name: "Files",
    settings: [
      {
        id: "editor",
        name: "Saving, formatting and long lines",
        about: "In the menu of an open file.",
        words: "editor autosave auto save format wrap markdown prettier",
        at: "files",
      },
    ],
  },
  {
    id: "machines",
    name: "Machines",
    settings: [
      {
        id: "machines",
        name: "Machines, storage and your phone",
        about: "What work can run on, and where versions of a project are kept.",
        words: "ssh remote host server cloud relay sync mobile hetzner digitalocean",
        at: "cloud",
      },
      {
        id: "recipe",
        name: "What the project needs to run",
        about: "Tools, ports and commands that set up any computer for it.",
        words: "environment recipe setup docker devcontainer",
        at: "environment",
      },
    ],
  },
  {
    id: "talking",
    name: "Dictation",
    settings: [
      {
        id: "dictation",
        name: "Speak instead of typing",
        about: "Heard by a model on this computer. No sound and no text leaves it, and nothing is sent off by itself.",
        words: "dictation voice speech microphone whisper language model talk",
      },
    ],
  },
  {
    id: "plugins",
    name: "Plugins",
    settings: [
      {
        id: "plugins",
        name: "Plugins",
        about: "Views, commands and terminal themes that others wrote. Their pages get only what you agree to.",
        words: "extensions addons add-ons install theme panel",
      },
    ],
  },
  {
    id: "shortcuts",
    name: "Shortcuts",
    settings: [
      {
        id: "keys",
        name: "Keyboard shortcuts",
        about: "Click one to press others. In a terminal, Ctrl with a letter stays with its program.",
        words: "keys keybindings hotkeys",
      },
    ],
  },
];

const plain = (s: string) => s.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");

/** The settings that have every word of `q` in them, in their sections. */
export function findSettings(q: string, all: Section[] = SECTIONS): Section[] {
  const words = plain(q).split(/\s+/).filter(Boolean);
  if (!words.length) return all;
  return all.flatMap((s) => {
    const settings = s.settings.filter((x) => {
      const text = plain(`${s.name} ${x.name} ${x.about} ${x.words ?? ""}`);
      return words.every((w) => text.includes(w));
    });
    return settings.length ? [{ ...s, settings }] : [];
  });
}
