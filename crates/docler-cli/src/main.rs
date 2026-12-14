fn main() {
    // SAFETY: the program has only this thread so far.
    #[cfg(feature = "docling")]
    unsafe {
        docler_cli::set_models_dir();
    }
    std::process::exit(docler_cli::main_from_args(std::env::args_os()));
}
