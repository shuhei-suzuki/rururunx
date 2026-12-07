function run(argv) {
    if (argv.length !== 1 || !/^[1-9][0-9]{0,9}$/.test(argv[0]) || /[^0-9]/.test(argv[0])) {
        return JSON.stringify({status: "invalid"});
    }
    const pid = Number(argv[0]);
    if (pid > 2147483647) {
        return JSON.stringify({status: "invalid"});
    }
    let addressed = false;
    try {
        const app = Application(pid);
        addressed = true;
        const terminals = app.terminals().map(terminal => ({
            id: terminal.id(),
            title: terminal.name(),
            cwd: terminal.workingDirectory()
        }));
        const frontmostId = terminals.length === 0
            ? null
            : app.frontWindow().selectedTab().focusedTerminal().id();
        return JSON.stringify({status: "ok", terminals, frontmostId});
    } catch (error) {
        const code = String(error).match(/\((-\d+)\)$/);
        const number = Number(error.errorNumber || error.number || (code && code[1]));
        if (!addressed && number === -2700) {
            // Measured: when no application process has this pid (it exited,
            // or a process that is not an application holds it), addressing
            // it fails with -2700 before any event is sent. The caller's
            // generation check decides staleness. A later -2700 stays a
            // script error; every other code, at any step, uses the table.
            return JSON.stringify({status: "process_gone"});
        }
        switch (number) {
        case -600:
        case -609: return JSON.stringify({status: "process_gone"});
        case -1743:
        case -1744: return JSON.stringify({status: "consent_required"});
        default: return JSON.stringify({status: "script_error"});
        }
    }
}
