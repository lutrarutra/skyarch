// Tells skyarch when OpenCode's own turn is over, for its logo in the bar (skyarch's docs/architecture.md, "How developer
// agents stand"): to the terminal it says that it works for as long as a helper does. And how it stands, for terminals that
// keep nothing of what is said to them: whether it waits for the person, and rests. Nothing of what is asked or answered
// is read or passed on: skyarch gets one word, and decides by the process that said it whose that is.
//
// To do without, put "-skyarch.turns" into "plugins" in your opencode.json.
import { spawn } from "node:child_process"

const SKYARCH = "/usr/bin/skyarch"

export default {
  id: "skyarch.turns",
  setup({ data, ui }) {
    // The sessions that were in front here, as other terminals may share the server; and how the turn that ended last did.
    const seen = new Set()
    let own
    let said = "on"
    // The last of the words for those terminals; the others mean "goes" there.
    let stands
    let timer
    let telling = Promise.resolve()

    const tell = (word) => {
      stands = ["waits", "rests"].includes(word) ? word : "goes"
      // One after the other, or an older word could come last.
      telling = telling.then(
        () =>
          new Promise((done) => {
            try {
              const child = spawn(SKYARCH, ["agent", "turn", word], { stdio: "ignore" })
              child.on("error", done)
              child.on("exit", done)
            } catch {
              done()
            }
          }),
      )
    }

    const look = () => {
      const running = (id) => data.session.status(id) === "running"
      const all = [...seen]
      const more = all.some((id) => {
        const helpers = data.session.family(id).filter((one) => one !== id)
        return (data.job?.list(id).length ?? 0) > 0 || helpers.some(running)
      })
      const works = all.some(running)
      const word = own && !works ? own + (more ? "-more" : "") : "on"
      if (word !== said) tell((said = word))
      const asks = (id) => {
        const { permission, form } = data.session
        return (permission?.list(id)?.length ?? 0) > 0 || (form?.list(id)?.length ?? 0) > 0
      }
      const waits = all.some((id) => data.session.family(id).some(asks))
      const now = waits ? "waits" : works || own ? "goes" : "rests"
      if (now !== stands) tell(now)
    }

    const stop = data.listen(({ details }) => {
      if (!/^(session\.(execution|inbox|viewed|deleted)|permission\.|form\.|shell\.|job\.)/.test(details.type)) return
      const route = ui.router.current()
      if (route.type === "session") seen.add(data.session.root(route.sessionID))
      const id = details.data?.sessionID
      if (seen.has(id)) {
        if (details.type === "session.deleted") seen.delete(id)
        // A new turn is told at once, or a short one would look like the answer before it.
        if (details.type === "session.execution.started" && said !== "on") tell((said = "on"))
        if (details.type === "session.execution.succeeded") own = "over"
        if (details.type === "session.execution.failed") own = "failed"
        if (details.type === "session.execution.interrupted") own = undefined
      }
      // What this event changed is in the data a moment later.
      clearTimeout(timer)
      timer = setTimeout(look, 50)
    })
    look()
    return () => {
      clearTimeout(timer)
      stop()
    }
  },
}
