//! Compatibility entry point; the installed CLI uses the same implementation.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !saiakera::cinematic_project::run(&args)? {
        std::process::exit(2);
    }
    Ok(())
}
