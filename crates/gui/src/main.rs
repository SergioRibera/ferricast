// A GUI program on Windows: started from Explorer or the Start menu it
// opens no console window. `attach_parent_console` gives the command-line
// modes their output back.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    ferricast_gui::desktop::main()
}
