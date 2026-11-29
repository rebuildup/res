import { execFile } from "node:child_process"
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent"

// res adapter for pi.
//
// Injects stored resource findings as a session message via
// `before_agent_start`. All observation and formatting logic lives in
// the `res` CLI (`res hook plain`); this extension only transports the
// text and fails open on any error — a missing `res` binary, a timeout,
// or malformed output must never break the session.
//
// The `res` binary is resolved from PATH at call time, so package
// updates and CLI upgrades stay independent.

const RES_BIN = process.env.RES_BIN || "res"
const HOOK_TIMEOUT_MS = 5000

function runResHook(sessionID: string): Promise<string> {
  return new Promise((resolve) => {
    const payload = JSON.stringify({
      hook_event_name: "UserPromptSubmit",
      session_id: sessionID || "pi",
    })
    const child = execFile(
      RES_BIN,
      ["hook", "plain"],
      { timeout: HOOK_TIMEOUT_MS, maxBuffer: 64 * 1024, windowsHide: true },
      (error, stdout) => {
        if (error) return resolve("")
        resolve(typeof stdout === "string" ? stdout.trim() : "")
      },
    )
    child.stdin?.on("error", () => {})
    child.stdin?.end(payload)
  })
}

function sessionIdOf(ctx: unknown): string {
  try {
    const c = ctx as {
      sessionManager?: { getSessionId?: () => string; getSessionFile?: () => string }
      sessionId?: string
    }
    return (
      c.sessionId ??
      c.sessionManager?.getSessionId?.() ??
      c.sessionManager?.getSessionFile?.() ??
      ""
    )
  } catch {
    return ""
  }
}

export default function (pi: ExtensionAPI) {
  pi.on("before_agent_start", async (event, ctx) => {
    try {
      // Custom-message-triggered runs carry no user prompt; injecting
      // resource context there adds noise without a new user turn.
      if (event.messageType !== "user") return
      const text = await runResHook(sessionIdOf(ctx))
      if (!text) return
      // Inject at system-prompt level: usability evaluation showed
      // custom-message injection is ignored by the model, while
      // system-prompt context reliably drives res usage.
      return {
        systemPrompt: `${event.systemPrompt}\n\n${text}`,
      }
    } catch {
      // Fail open.
      return
    }
  })
}
