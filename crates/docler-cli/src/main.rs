use std::path::PathBuf;

use clap::{Parser, Subcommand};
use docler::{Source, pdf};

#[derive(Parser)]
#[command(name = "docler", version, about = "Document-to-Markdown converter")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect a file's MIME type and (for PDFs) page count and encryption status.
    Info {
        path: PathBuf,
        #[arg(long)]
        password: Option<String>,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Info { path, password } => match Source::from_path(&path) {
            Ok(src) => {
                println!("MIME: {}", src.mime_type);
                println!("Size: {} bytes", src.data.len());
                if src.mime_type == "application/pdf" {
                    match pdf::inspect_pdf(&src.data, password.as_deref()) {
                        Ok(info) => {
                            println!("Pages: {}", info.page_count);
                            println!("Encrypted: {}", info.is_encrypted);
                            if let Some(title) = info.title {
                                println!("Title: {title}");
                            }
                            if let Some(author) = info.author {
                                println!("Author: {author}");
                            }
                        }
                        Err(err) => {
                            eprintln!("PDF inspection failed: {err}");
                            std::process::exit(1);
                        }
                    }
                }
            }
            Err(err) => {
                eprintln!("Error: {err}");
                std::process::exit(1);
            }
        },
    }
}
