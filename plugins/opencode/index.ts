import { Plugin } from "@opencode/plugin"
import { spawn } from "node:child_process"

// res adapter for OpenCode.
//
// Injects stored resource findings into the model context via the
// session `context` hook. All observation and formatting logic lives in
// the `res` CLI (`res hook plain`); this plugin only transports the
// text and fails open on any error — a missing `res` binary, a timeout,
// or malformed output must never break the host session.
//
// The `res` binary is resolved from PATH at call time, so plugin
// updates and CLI upgrades stay independent.

const RES_BIN = process.env.RES_BIN || "res"
const HOOK_TIMEOUT_MS = 5000

function runResHook(sessionID: string): Promise<string> {
  return new Promise((resolve) => {
    let child
    try {
      child = spawn(RES_BIN, ["hook", "plain"], {
        stdio: ["pipe", "pipe", "ignore"],
        windowsHide: true,
      })
    } catch {
      return resolve("")
    }
    let out = ""
    let done = false
    const finish = (text: string) => {
      if (done) return
      done = true
      clearTimeout(timer)
      try {
        child.kill()
      } catch {}
      resolve(text)
    }
    const timer = setTimeout(() => finish(""), HOOK_TIMEOUT_MS)
    child.on("error", () => finish(""))
    child.stdout?.on("data", (chunk) => {
      if (out.length < 64 * 1024) out += chunk.toString()
    })
    child.on("close", () => finish(out.trim()))
    // EPIPE guard: if `res` exits before reading stdin, the write
    // errors asynchronously — swallow it; `close`/`error` already
    // resolve the promise.
    child.stdin?.on("error", () => {})
    try {
      child.stdin?.write(
        JSON.stringify({
          hook_event_name: "UserPromptSubmit",
          session_id: sessionID || "opencode",
        }),
      )
      child.stdin?.end()
    } catch {
      finish("")
    }
  })
}

export default Plugin.define({
  id: "res",
  async setup(ctx) {
    await ctx.session.hook("context", async (event) => {
      try {
        const e = event as {
          sessionID?: string
          session_id?: string
          system?: unknown
        }
        const sessionID = e.sessionID ?? e.session_id ?? ""
        const text = await runResHook(sessionID)
        if (!text) return
        if (!Array.isArray(e.system)) e.system = []
        ;(e.system as { type: string; text: string }[]).push({
          type: "text",
          text,
        })
      } catch {
        // Fail open: never break context assembly.
      }
    })
  },
})
