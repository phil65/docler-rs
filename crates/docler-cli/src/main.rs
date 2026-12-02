use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use docler::{
    Converter, ExportOptions, MarkerStyle, OcrClassifier, PdfOxide, RenderOptions, Request, Source,
    Undoc, Unpdf, convert, pdf,
};

#[derive(Parser)]
#[command(name = "docler", version, about = "Document-to-Markdown converter")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum MarkerArg {
    Docler,
    Comment,
    None,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect a file's MIME type and (for PDFs) page count, encryption, and per-page OCR status.
    Info {
        path: PathBuf,
        #[arg(long)]
        password: Option<String>,
    },
    /// Convert a document to Markdown (or JSON).
    Convert {
        path: PathBuf,
        /// Converter name (`unpdf`, `pdf_oxide`, `undoc`).
        #[arg(short = 'c', long = "converter", default_value = "unpdf")]
        converter: String,
        /// 1-based page selection (e.g. `1-3,5,8-`).
        #[arg(long)]
        pages: Option<String>,
        /// PDF password.
        #[arg(long)]
        password: Option<String>,
        /// Skip image extraction.
        #[arg(long)]
        no_images: bool,
        /// Write Markdown output to a file instead of stdout.
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
        /// Export `document.md` and extracted images to a directory.
        #[arg(long, conflicts_with = "output")]
        export_dir: Option<PathBuf>,
        /// Page marker style in rendered Markdown.
        #[arg(long, value_enum, default_value_t = MarkerArg::Docler)]
        markers: MarkerArg,
        /// Output full `Document` JSON instead of Markdown.
        #[arg(long)]
        json: bool,
    },
}

fn build_converter(name: &str) -> Result<Box<dyn Converter>, String> {
    match name {
        "unpdf" => Ok(Box::new(Unpdf)),
        "pdf_oxide" | "pdf-oxide" => Ok(Box::new(PdfOxide)),
        "undoc" => Ok(Box::new(Undoc)),
        other => Err(format!(
            "unknown converter `{other}` (available: unpdf, pdf_oxide, undoc)"
        )),
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(err) = run(cli).await {
        eprintln!("Error: {err}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::Info { path, password } => {
            let src = Source::from_path(&path).map_err(|e| e.to_string())?;
            println!("MIME: {}", src.mime_type);
            println!("Size: {} bytes", src.data.len());
            if src.mime_type == "application/pdf" {
                let info =
                    pdf::inspect_pdf(&src.data, password.as_deref()).map_err(|e| e.to_string())?;
                println!("Pages: {}", info.page_count);
                println!("Encrypted: {}", info.is_encrypted);
                if let Some(title) = info.title {
                    println!("Title: {title}");
                }
                if let Some(author) = info.author {
                    println!("Author: {author}");
                }

                let pdf_bytes = if info.is_encrypted {
                    pdf::decrypt_pdf(&src.data, password.as_deref()).map_err(|e| e.to_string())?
                } else {
                    src.data
                };
                let classifier = OcrClassifier::new();
                let pages = classifier
                    .classify(pdf_bytes, None)
                    .await
                    .map_err(|e| e.to_string())?;
                let ocr_pages: Vec<String> = pages
                    .iter()
                    .filter(|p| p.needs_ocr)
                    .map(|p| match &p.ocr_reason {
                        Some(reason) => format!("{} ({reason})", p.page),
                        None => p.page.to_string(),
                    })
                    .collect();
                if ocr_pages.is_empty() {
                    println!("Needs OCR: none");
                } else {
                    println!("Needs OCR: {}", ocr_pages.join(", "));
                }
            }
            Ok(())
        }
        Command::Convert {
            path,
            converter,
            pages,
            password,
            no_images,
            output,
            export_dir,
            markers,
            json,
        } => {
            let conv = build_converter(&converter)?;
            let src = Source::from_path(&path).map_err(|e| e.to_string())?;
            let mut req = match pages {
                Some(spec) => Request::pages(&spec).map_err(|e| e.to_string())?,
                None => Request::default(),
            };
            if let Some(pw) = password {
                req = req.with_password(pw);
            }
            if no_images {
                req = req.with_images(false);
            }

            let doc = convert(conv.as_ref(), src, &req)
                .await
                .map_err(|e| e.to_string())?;

            let marker_style = match markers {
                MarkerArg::Docler => MarkerStyle::Docler,
                MarkerArg::Comment => MarkerStyle::Comment,
                MarkerArg::None => MarkerStyle::None,
            };
            let render_opts = RenderOptions {
                markers: marker_style,
                ..RenderOptions::default()
            };

            if let Some(dir) = export_dir {
                let export_opts = ExportOptions {
                    render: render_opts,
                    ..ExportOptions::default()
                };
                doc.export_dir(&dir, &export_opts)
                    .map_err(|e| e.to_string())?;
            } else if json {
                let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
                write_output(output, &text)?;
            } else {
                let md = doc.markdown(&render_opts);
                write_output(output, &md)?;
            }
            Ok(())
        }
    }
}

fn write_output(output: Option<PathBuf>, content: &str) -> Result<(), String> {
    if let Some(path) = output {
        std::fs::write(&path, content).map_err(|e| e.to_string())?;
    } else {
        println!("{content}");
    }
    Ok(())
}
