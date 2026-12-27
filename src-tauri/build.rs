fn main() {
    for name in ["NOTES_API_BASE_URL", "NOTES_DESKTOP_CLIENT_ID", "NOTES_DESKTOP_CLIENT_SECRET"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    tauri_build::build()
}
