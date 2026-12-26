// Yalnızca deneme: açıldığını bir dosyaya yazıp kapanan, penceresiz program.
#![windows_subsystem = "windows"]
fn main() {
    let exe = std::env::current_exe().unwrap();
    let _ = std::fs::write(exe.with_extension("opened.txt"), "opened");
}
