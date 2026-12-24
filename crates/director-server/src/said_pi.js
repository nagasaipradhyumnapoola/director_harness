// Tells Director when Pi works and when it is done.
import { spawn } from "node:child_process";

export default function (pi) {
  const tell = (name, ctx) => {
    try {
      const said = { hook_event_name: name, session_id: ctx.sessionManager.getSessionId() };
      const to = spawn("DIRECTOR", ["agent-said"], {
        stdio: ["pipe", "ignore", "ignore"],
        windowsHide: true,
      });
      to.on("error", () => {});
      to.stdin.on("error", () => {});
      to.stdin.end(JSON.stringify(said));
    } catch {
      // The agent goes on all the same.
    }
  };
  pi.on("session_start", (_event, ctx) => tell("SessionStart", ctx));
  pi.on("agent_start", (_event, ctx) => tell("UserPromptSubmit", ctx));
  pi.on("agent_settled", (_event, ctx) => tell("Stop", ctx));
}
