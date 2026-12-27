//! Puts the icon, the name and the version into the program file on Windows.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        let icon = "../../packaging/windows/gema-terminal.ico";
        println!("cargo:rerun-if-changed={icon}");
        winresource::WindowsResource::new()
            .set_icon(icon)
            .set("ProductName", "Gema Terminal")
            .set("FileDescription", "Gema Terminal")
            .compile()
            .expect("could not add the icon and version to the program");
    }
}
