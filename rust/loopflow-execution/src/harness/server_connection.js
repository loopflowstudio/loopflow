import { mkdtempSync as makeWakeDirectory, rmSync as removeWakeDirectory, statSync as markerStamp } from "node:fs";
import { createConnection as connectMachineServer, createServer as listenForControl } from "node:net";
import { dirname as socketDirectory } from "node:path";

function checkoutMissing() {
  if (!spec.repo) return false;
  try { return !markerStamp(spec.repo).isDirectory(); } catch { return true; }
}

// Every launch reads its own news: its unread steers and what changed on its
// Tasks. It compares the markers a steer for it touches against its last
// check, as a Claude tool hook does, and only when one is newer starts
// `lf __context-block --moment steer`, which claims them from the store.
// Nothing here throws: lf logs a store it cannot read, and the conversation
// goes on.
function ownNews(callback, log, args = [], options = {}) {
  const seen = process.env.LF_STEER_SEEN;
  if (!seen) return "";
  const stamp = (path) => {
    try { return path ? markerStamp(path).mtimeMs : undefined; } catch { return undefined; }
  };
  const checked = stamp(seen);
  const quiet = [spec.steers, process.env.LF_STEER_SESSION, process.env.LF_STEER_TASK]
    .every((marker) => { const saved = stamp(marker); return saved === undefined || checked > saved; });
  if (checked !== undefined && quiet) {
    const reported = stamp(`${seen}.checkout-missing`) !== undefined;
    if (checkoutMissing() === reported) return "";
  }
  try {
    const output = execFileSync(spec.executable, ["__context-block", ...args, "--moment", "steer"], {
      env: process.env, cwd: spec.home, ...options, input: JSON.stringify(callback), encoding: "utf8", timeout: 10000,
      stdio: ["pipe", "pipe", "pipe"] });
    return output.trim() ? JSON.parse(output).hookSpecificOutput.additionalContext : "";
  } catch (error) {
    log(`steer check failed: ${error.message.split("\n")[0]}`);
    return "";
  }
}

// A managed launch reports each boundary for the server to record: one
// machine.sock connection, as a hook makes one request: connect, the hello a
// hook sends, one session.boundary, close. The server's connection slot is
// back as soon as the answer arrives. Nothing here throws: an unanswered
// boundary is a recording gap, one `recording gap` line per changed failure
// through `log`, and the next boundary sends the open gap. `wake` is the
// socket where the server wakes this conversation once it is idle (`wakeSocket`).
function machineServer(delivery, log, wake = null) {
  const adapter = process.env.LF_PROVIDER_CONTEXT ? JSON.parse(process.env.LF_PROVIDER_CONTEXT) : null;
  let queue = Promise.resolve();
  let gap;

  // The two seconds cover connecting, the hello and the answer.
  const ask = (operation) => new Promise((resolve, reject) => {
    if (!spec.server) throw new Error("Machine server socket unavailable");
    const socket = connectMachineServer(spec.server.socket);
    // The provider's exit never waits on this connection.
    socket.unref();
    socket.setEncoding("utf8");
    let buffer = "";
    let timer;
    const finish = (error, result) => {
      clearTimeout(timer);
      socket.destroy();
      if (error) reject(error); else resolve(result);
    };
    timer = setTimeout(() => finish(new Error("Loopflow server did not answer within 2s")), 2000);
    timer.unref();
    socket.on("error", finish);
    socket.on("close", () => finish(new Error("Loopflow server closed the connection")));
    socket.on("data", (chunk) => {
      buffer += chunk;
      for (let end = buffer.indexOf("\n"); end >= 0; end = buffer.indexOf("\n")) {
        let message;
        try { message = JSON.parse(buffer.slice(0, end)); } catch (error) { return finish(error); }
        buffer = buffer.slice(end + 1);
        if (message.type === "welcome") {
          socket.write(`${JSON.stringify({ type: "request", id: "boundary", operation, idempotency_key: null })}\n`);
        } else if (message.type === "response") {
          finish(undefined, message.result);
        } else if (message.type === "error") {
          const { sentence, machine } = message;
          if ((sentence !== null && typeof sentence !== "string") ||
              (machine !== null && typeof machine !== "string") ||
              (sentence === null && machine === null)) {
            return finish(new Error("Cannot read the server error. Update Loopflow."));
          }
          const line = sentence === null ? machine : machine === null ? sentence :
            sentence + (/[.!?]$/.test(sentence) ? " " : ": ") + machine;
          finish(new Error(`${message.code}: ${line}`));
        }
      }
    });
    socket.write(`${JSON.stringify({ type: "hello", revision: spec.server.revision,
      min_revision: spec.server.min_revision, client: { kind: "plugin", platform: spec.server.platform,
        name: spec.server.name, version: spec.server.version } })}\n`);
  });
  const send = async (moment, callback, skippable) => {
    // Only a turn end needs no provider context.
    if (!adapter && moment !== "stop") return undefined;
    // While the server doesn't answer, a boundary later reports repeat isn't
    // worth another two seconds: it goes into the open gap instead.
    if (skippable && gap) return undefined;
    try {
      const answer = await ask({ kind: "session.boundary", moment, delivery, adapter, callback,
        gap: gap ? { first: gap.first, last: gap.last } : null, printed: [],
        inbox: wake ? { socket: wake } : null });
      if (gap) log(`recording gap closed (${gap.message}); lf records from here`);
      gap = undefined;
      return answer;
    } catch (error) {
      const now = Math.floor(Date.now() / 1000);
      const message = `session boundary: ${error.message.split("\n")[0]}`;
      if (gap?.message !== message) {
        log(`recording gap: ${message}; the conversation goes on without lf's records`);
      }
      gap = { first: gap?.first ?? now, last: now, message };
      return undefined;
    }
  };
  return {
    // Boundaries go to the server in the order the provider reported them.
    // A `skippable` one is dropped while a gap is open.
    boundary(moment, callback, { skippable = false } = {}) {
      const answer = queue.then(() => send(moment, callback, skippable));
      queue = answer;
      return answer;
    },
  };
}

// A work session hears the Machine server while it sits idle: a Unix socket
// in a directory only this account can enter, on a path short enough for a
// socket address. The server connects, writes one JSON line naming the
// conversation and the rendered steers, and closes its side; `start` asks the
// provider for a turn, and `started` goes back once it took the message. A
// connection that closes without it leaves the steers for the next boundary.
// Returns the socket's path, or null when it cannot listen: the steer then
// waits for the next turn. Nothing here throws or keeps the provider alive.
//
// The same socket takes step lines, busy or idle: a JSON line naming the
// conversation and `steps`, each `{key, text}`. `post` shows them without a
// turn, dropping keys the conversation already holds, and `posted` goes back.
// A launch that passes no `post` refuses them.
function wakeSocket(start, log, post) {
  try {
    const directory = makeWakeDirectory("/tmp/lf-wake-");
    const listener = listenForControl({ allowHalfOpen: true }, (socket) => {
      let wire = "";
      socket.setEncoding("utf8");
      socket.on("error", () => {});
      socket.on("data", (chunk) => { wire += chunk; });
      socket.on("end", async () => {
        try {
          const { thread, text, steps } = JSON.parse(wire);
          if (steps) {
            if (!post) throw new Error("this conversation shows no step lines");
            await post(thread, steps);
            socket.end("posted\n");
            return;
          }
          await start(thread, text);
          socket.end("started\n");
        } catch (error) {
          log(`wake socket message not taken: ${String(error?.message ?? error).split("\n")[0]}`);
          socket.destroy();
        }
      });
    });
    listener.on("error", (error) => log(`idle wake socket: ${error.message}`));
    listener.listen(`${directory}/s`);
    listener.unref();
    process.on("exit", () => removeWakeDirectory(directory, { recursive: true, force: true }));
    return `${directory}/s`;
  } catch (error) {
    log(`idle wake socket: ${error.message}`);
    return null;
  }
}

// Older wake listeners take any JSON line as a steer. Model changes use a
// separate socket in the private Machine directory and never start a turn.
// switch.rs derives the same address from the recorded AgentProcess ID.
function modelSocket(wake, switchModel, log) {
  if (!wake || !spec.server || !process.env.LF_PROVIDER_CONTEXT) return;
  const { agent_process_id: processId } = JSON.parse(process.env.LF_PROVIDER_CONTEXT);
  if (!/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(processId)) return;
  const path = `${socketDirectory(spec.server.socket)}/model-${processId}.sock`;
  const listener = listenForControl({ allowHalfOpen: true }, (socket) => {
    let wire = "";
    socket.setEncoding("utf8");
    socket.setTimeout(5000, () => socket.destroy());
    socket.on("error", () => {});
    socket.on("data", (chunk) => {
      wire += chunk;
      if (wire.length > 4096) socket.destroy();
    });
    socket.on("end", async () => {
      try {
        const { thread, model } = JSON.parse(wire);
        const at = typeof model === "string" ? model.indexOf("/") : -1;
        if (typeof thread !== "string" || at < 1 || at === model.length - 1) {
          throw new Error("Expected a thread and provider/model");
        }
        await switchModel(thread, model.slice(0, at), model.slice(at + 1));
        socket.end("switched\n");
      } catch (error) {
        const message = String(error?.message ?? error).split("\n")[0].slice(0, 512);
        socket.end(`error:${message || "The provider could not change models"}\n`);
      }
    });
  });
  listener.on("error", (error) => log(`model socket: ${error.message}`));
  listener.listen(path, () => {
    process.on("exit", () => removeWakeDirectory(path, { force: true }));
  });
  listener.unref();
}
