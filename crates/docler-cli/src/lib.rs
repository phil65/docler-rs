//! The `docler-rs` command line: shared by the Rust binary and the Python package's console
//! script ([`main_from_args`]).

use std::collections::HashSet;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use docler::{
    AzureDocIntelligence, Calamine, Converter, ConverterConfig, Csv, DataLab, DoclingServe,
    Document, Error, ExportOptions, Html, LlamaParse, MarkerStyle, Mistral, OcrClassifier,
    PageImageOptions, PageSelection, PdfLayout, PdfOxide, Region, RenderOptions, Request, Source,
    Text, Undoc, Unpdf, Upstage, convert, pdf, render_pages,
};

#[derive(Parser)]
#[command(name = "docler-rs", version, about = "Document-to-Markdown converter")]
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

#[derive(Args)]
struct ConvertArgs {
    /// One or more input document paths.
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Converter short name or path to a JSON `ConverterConfig` file.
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
    /// Write output to a file instead of stdout.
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
}

#[derive(Args)]
struct RenderArgs {
    /// PDF file.
    path: PathBuf,
    /// 1-based page selection (e.g. `4`, `1-3,5`).
    #[arg(long)]
    pages: String,
    /// Part of the page, as fractions from its top left: `left,top,right,bottom`
    /// (`0,0.5,1,1` is the lower half).
    #[arg(long, value_parser = parse_region)]
    region: Option<Region>,
    /// Resolution in dots per inch.
    #[arg(long, default_value_t = 150.0)]
    dpi: f32,
    /// Most pixels of the longer side.
    #[arg(long)]
    max_size: Option<u32>,
    /// Most seconds for each page.
    #[arg(long, default_value_t = 30)]
    timeout: u64,
    /// PDF password.
    #[arg(long)]
    password: Option<String>,
    /// Directory for the images, named `<file>-p<page>.png`.
    #[arg(short = 'o', long, default_value = ".")]
    output_dir: PathBuf,
}

fn parse_region(input: &str) -> Result<Region, String> {
    let edges: Vec<f32> = input
        .split(',')
        .map(|edge| edge.trim().parse().map_err(|e| format!("`{edge}`: {e}")))
        .collect::<Result<_, _>>()?;
    let [left, top, right, bottom] = edges[..] else {
        return Err("expected left,top,right,bottom".to_owned());
    };
    Region::new(left, top, right, bottom).map_err(|e| e.to_string())
}

#[derive(Subcommand)]
enum Command {
    /// Inspect a file's MIME type and (for PDFs) page count, encryption, and per-page OCR status.
    Info {
        path: PathBuf,
        #[arg(long)]
        password: Option<String>,
    },
    /// Convert one or more documents to Markdown (or JSON).
    Convert(ConvertArgs),
    /// Render PDF pages, or a region of them, as PNG images.
    Render(RenderArgs),
    /// List compiled-in converters, their capabilities, and supported MIME types.
    Converters,
    /// Print the JSON Schema for `ConverterConfig`.
    Schema,
    /// Manage the models of the `docling` converter.
    #[cfg(feature = "docling")]
    Models {
        #[command(subcommand)]
        command: ModelsCommand,
    },
    /// Run the HTTP API server (`/v1/convert`, `/v1/pdf/metadata`, `/v1/converters`, `/v1/schema`).
    #[cfg(feature = "serve")]
    Serve {
        /// Address to bind (`127.0.0.1` by default; non-loopback requires `DOCLER_API_TOKEN`).
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// TCP port to listen on.
        #[arg(long, default_value_t = 8000)]
        port: u16,
    },
}

#[cfg(feature = "docling")]
#[derive(Subcommand)]
enum ModelsCommand {
    /// Download the models (about 480 MB). Files that are there already are kept.
    Download {
        /// Folder for the models [default: `DOCLING_RS_MODELS_DIR`, else the user's cache].
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

/// Let docling.rs find the models in [`docler::docling_models_dir`].
///
/// # Safety
///
/// Sets an environment variable: no other thread may be running.
#[cfg(feature = "docling")]
pub unsafe fn set_models_dir() {
    // SAFETY: passed on to the caller.
    unsafe { std::env::set_var(docler::DOCLING_MODELS_ENV, docler::docling_models_dir()) };
}

fn resolve_converter(spec: &str) -> Result<Arc<dyn Converter>, String> {
    if spec.ends_with(".json") || Path::new(spec).is_file() {
        let raw = std::fs::read_to_string(spec)
            .map_err(|e| format!("failed to read config `{spec}`: {e}"))?;
        let cfg: ConverterConfig = serde_json::from_str(&raw)
            .map_err(|e| format!("failed to parse config `{spec}`: {e}"))?;
        return cfg
            .build()
            .map_err(|e| format!("failed to build converter from `{spec}`: {e}"));
    }

    match spec {
        "unpdf" => Ok(Arc::new(Unpdf)),
        "pdf_oxide" | "pdf-oxide" => Ok(Arc::new(PdfOxide)),
        "pdf_layout" | "pdf-layout" => Ok(Arc::new(PdfLayout)),
        "undoc" => Ok(Arc::new(Undoc)),
        "html" => Ok(Arc::new(Html)),
        "text" => Ok(Arc::new(Text)),
        "calamine" => Ok(Arc::new(Calamine)),
        "csv" => Ok(Arc::new(Csv::new())),
        #[cfg(feature = "docling")]
        "docling" => Ok(Arc::new(docler::Docling::new())),
        #[cfg(not(feature = "docling"))]
        "docling" => Err(
            "this build has no `docling` converter; install it with `cargo install \
             --git https://github.com/phil65/docler-rs docler-cli --features docling`"
                .to_owned(),
        ),
        "mistral" => Mistral::from_env()
            .map(|c| Arc::new(c) as Arc<dyn Converter>)
            .map_err(|e| e.to_string()),
        "azure" => AzureDocIntelligence::from_env()
            .map(|c| Arc::new(c) as Arc<dyn Converter>)
            .map_err(|e| e.to_string()),
        "docling_serve" | "docling-serve" => Ok(Arc::new(DoclingServe::default())),
        "datalab" => DataLab::from_env()
            .map(|c| Arc::new(c) as Arc<dyn Converter>)
            .map_err(|e| e.to_string()),
        "upstage" => Upstage::from_env()
            .map(|c| Arc::new(c) as Arc<dyn Converter>)
            .map_err(|e| e.to_string()),
        "llamaparse" => LlamaParse::from_env()
            .map(|c| Arc::new(c) as Arc<dyn Converter>)
            .map_err(|e| e.to_string()),
        other => Err(format!(
            "unknown converter `{other}` (available: unpdf, pdf_oxide, pdf_layout, undoc, html, text, calamine, csv, docling, \
             mistral, azure, docling_serve, datalab, upstage, llamaparse; or a JSON config file)"
        )),
    }
}

/// Run the CLI with `args` (the first one is the program name) and return the process exit
/// code: 0 on success, 1 on a failed command, clap's code for usage errors (2) and for
/// `--help` / `--version` (0).
pub fn main_from_args<I, T>(args: I) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(err) => {
            // Help and version go to stdout with exit code 0, usage errors to stderr.
            let _ = err.print();
            return err.exit_code();
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("Error: failed to start the async runtime: {err}");
            return 1;
        }
    };
    match runtime.block_on(run(cli)) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("Error: {err}");
            1
        }
    }
}

async fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::Info { path, password } => run_info(&path, password.as_deref()).await,
        Command::Convert(args) => run_convert(args).await,
        Command::Render(args) => run_render(&args),
        Command::Converters => run_converters(),
        Command::Schema => run_schema(),
        #[cfg(feature = "docling")]
        Command::Models {
            command: ModelsCommand::Download { dir },
        } => run_models_download(dir).await,
        #[cfg(feature = "serve")]
        Command::Serve { host, port } => {
            tracing_subscriber::fmt()
                .with_env_filter(
                    tracing_subscriber::EnvFilter::try_from_default_env()
                        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
                )
                // No color codes when the log goes to a file or a container log.
                .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
                .init();
            let settings = docler_server::ApiSettings::from_env();
            docler_server::serve(&host, port, settings).await
        }
    }
}

async fn run_info(path: &Path, password: Option<&str>) -> Result<(), String> {
    let src = Source::from_path(path).map_err(|e| e.to_string())?;
    print_line(format_args!("MIME: {}", src.mime_type))?;
    print_line(format_args!("Size: {} bytes", src.data.len()))?;
    if src.mime_type == "application/pdf" {
        let info = pdf::inspect_pdf(&src.data, password).map_err(|e| e.to_string())?;
        print_line(format_args!("Pages: {}", info.page_count))?;
        print_line(format_args!("Encrypted: {}", info.is_encrypted))?;
        if let Some(title) = info.title {
            print_line(format_args!("Title: {title}"))?;
        }
        if let Some(author) = info.author {
            print_line(format_args!("Author: {author}"))?;
        }

        let pdf_bytes = if info.is_encrypted {
            pdf::decrypt_pdf(&src.data, password).map_err(|e| e.to_string())?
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
            print_line(format_args!("Needs OCR: none"))?;
        } else {
            print_line(format_args!("Needs OCR: {}", ocr_pages.join(", ")))?;
        }
    }
    Ok(())
}

async fn run_convert(args: ConvertArgs) -> Result<(), String> {
    let conv = resolve_converter(&args.converter)?;
    let mut req = match args.pages {
        Some(spec) => Request::pages(&spec).map_err(|e| e.to_string())?,
        None => Request::default(),
    };
    if let Some(pw) = args.password {
        req = req.with_password(pw);
    }
    if args.no_images {
        req = req.with_images(false);
    }

    let render_opts = RenderOptions {
        markers: match args.markers {
            MarkerArg::Docler => MarkerStyle::Docler,
            MarkerArg::Comment => MarkerStyle::Comment,
            MarkerArg::None => MarkerStyle::None,
        },
        ..RenderOptions::default()
    };
    let export_opts = ExportOptions {
        render: render_opts.clone(),
        ..ExportOptions::default()
    };

    // A file that fails is reported, and the others are written: they may be paid for
    let several = args.paths.len() > 1;
    let mut docs: Vec<(&Path, Document)> = Vec::new();
    let mut failed = 0_usize;
    let mut not_tried = 0_usize;
    let mut used = HashSet::with_capacity(args.paths.len());
    for (index, path) in args.paths.iter().enumerate() {
        let export_dir = args.export_dir.as_ref().map(|dir| {
            if several {
                dir.join(unique_subdir_name(path, &mut used))
            } else {
                dir.clone()
            }
        });
        let result = convert_file(conv.as_ref(), path, &req).await;
        let result = result.and_then(|doc| match &export_dir {
            Some(dir) => doc.export_dir(dir, &export_opts).map(|()| None),
            None => Ok(Some(doc)),
        });
        match result {
            Ok(doc) => docs.extend(doc.map(|doc| (path.as_path(), doc))),
            Err(e) if several => {
                eprintln!("Error: {}: {e}", path.display());
                failed += 1;
                if concerns_all_files(&e) {
                    not_tried = args.paths.len() - index - 1;
                    break;
                }
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }

    if !docs.is_empty() {
        let text = if args.json {
            let only_docs: Vec<&Document> = docs.iter().map(|(_, d)| d).collect();
            if several {
                serde_json::to_string_pretty(&only_docs)
            } else {
                serde_json::to_string_pretty(only_docs[0])
            }
            .map_err(|e| e.to_string())?
        } else if several {
            docs.iter()
                .map(|(path, doc)| {
                    format!(
                        "<!-- docler:source {} -->\n\n{}",
                        path.display(),
                        doc.markdown(&render_opts)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n---\n\n")
        } else {
            docs[0].1.markdown(&render_opts)
        };
        let output = match args.output {
            Some(path) if failed > 0 => Some(partial_output(path)),
            output => output,
        };
        write_output(output, &text)?;
    }

    if failed > 0 {
        let mut message = format!("{failed} of {} files failed", args.paths.len());
        if not_tried > 0 {
            message.push_str(&format!(", {not_tried} not tried"));
        }
        return Err(message);
    }
    Ok(())
}

/// The other files would fail in the same way: a wrong API key, or a server that can't be reached.
fn concerns_all_files(error: &Error) -> bool {
    match error {
        Error::Http {
            status, retryable, ..
        } => matches!(status, Some(401 | 403)) || (status.is_none() && *retryable),
        _ => false,
    }
}

/// Where a result goes that lacks files: `all.partial.md` if there is an older `all.md`, which may
/// be complete.
fn partial_output(path: PathBuf) -> PathBuf {
    let has_content = |file: std::fs::Metadata| file.is_file() && file.len() > 0;
    // Also with `-o /dev/stdout`, which is a file after `>> log`
    if path.starts_with("/dev") || !std::fs::metadata(&path).is_ok_and(has_content) {
        return path;
    }
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(".partial");
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    let partial = path.with_file_name(name);
    eprintln!(
        "Warning: {} is kept, the incomplete result is in {}",
        path.display(),
        partial.display()
    );
    partial
}

async fn convert_file(
    converter: &dyn Converter,
    path: &Path,
    req: &Request,
) -> docler::Result<Document> {
    convert(converter, Source::from_path(path)?, req).await
}

fn run_render(args: &RenderArgs) -> Result<(), String> {
    let name = args.path.display();
    let data = std::fs::read(&args.path).map_err(|e| format!("{name}: {e}"))?;
    let pages = PageSelection::parse(&args.pages).map_err(|e| e.to_string())?;
    let options = PageImageOptions {
        region: args.region.unwrap_or(Region::PAGE),
        dpi: args.dpi,
        max_size: args.max_size,
        timeout: Duration::from_secs(args.timeout),
    };
    let images = render_pages(&data, &pages, args.password.as_deref(), &options)
        .map_err(|e| format!("{name}: {e}"))?;
    std::fs::create_dir_all(&args.output_dir).map_err(|e| e.to_string())?;
    let stem = args.path.file_stem().unwrap_or_default().to_string_lossy();
    for image in images {
        let path = args.output_dir.join(format!("{stem}-p{}.png", image.page));
        std::fs::write(&path, &image.data).map_err(|e| format!("{}: {e}", path.display()))?;
        print_line(format_args!("{}", path.display()))?;
        if !image.missing.is_empty() {
            let missing = image.missing.join(", ");
            eprintln!("Warning: page {}: could not paint {missing}", image.page);
        }
    }
    Ok(())
}

#[cfg(feature = "docling")]
async fn run_models_download(dir: Option<PathBuf>) -> Result<(), String> {
    let default = docler::docling_models_dir();
    let dir = dir.unwrap_or_else(|| default.clone());
    eprintln!("Models in {}", dir.display());
    docler::download_docling_models(&dir, |file| eprintln!("  downloading {file}"))
        .await
        .map_err(|e| e.to_string())?;
    if dir == default {
        eprintln!("Ready: the docling converter finds them there.");
    } else {
        let env = docler::DOCLING_MODELS_ENV;
        eprintln!("Ready: set {env} to this folder.");
    }
    Ok(())
}

fn unique_subdir_name(path: &Path, used: &mut HashSet<String>) -> String {
    let base = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("document");
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}-{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

struct ConverterRow {
    name: String,
    kind: &'static str,
    images: &'static str,
    price: String,
    mimes: String,
}

fn run_converters() -> Result<(), String> {
    let rows: Vec<ConverterRow> = docler::builtin_converters()
        .into_iter()
        .map(|info| ConverterRow {
            kind: if info.remote { "remote" } else { "local" },
            images: if info.images { "yes" } else { "no" },
            price: info
                .price_per_page_usd
                .map_or_else(|| "-".to_owned(), |p| format!("${p}")),
            mimes: info.mime_types.join(", "),
            name: info.name,
        })
        .collect();

    let w_name = rows
        .iter()
        .map(|r| r.name.len())
        .max()
        .unwrap_or(0)
        .max("CONVERTER".len());
    let w_kind = rows
        .iter()
        .map(|r| r.kind.len())
        .max()
        .unwrap_or(0)
        .max("KIND".len());
    let w_images = rows
        .iter()
        .map(|r| r.images.len())
        .max()
        .unwrap_or(0)
        .max("IMAGES".len());
    let w_price = rows
        .iter()
        .map(|r| r.price.len())
        .max()
        .unwrap_or(0)
        .max("PRICE/PAGE".len());

    print_line(format_args!(
        "{:<w_name$}  {:<w_kind$}  {:<w_images$}  {:<w_price$}  MIME TYPES",
        "CONVERTER", "KIND", "IMAGES", "PRICE/PAGE",
    ))?;
    for row in &rows {
        print_line(format_args!(
            "{:<w_name$}  {:<w_kind$}  {:<w_images$}  {:<w_price$}  {}",
            row.name, row.kind, row.images, row.price, row.mimes,
        ))?;
    }
    Ok(())
}

fn run_schema() -> Result<(), String> {
    let schema = ConverterConfig::json_schema();
    let text = serde_json::to_string_pretty(&schema).map_err(|e| e.to_string())?;
    print_line(format_args!("{text}"))
}

/// Write a line to standard output.
fn print_line(line: std::fmt::Arguments<'_>) -> Result<(), String> {
    write_line(std::io::stdout().lock(), line)
}

/// `println!` panics if it can't write. That whoever reads the output has enough of it, as in
/// `| head`, is no error.
fn write_line(mut out: impl Write, line: std::fmt::Arguments<'_>) -> Result<(), String> {
    match writeln!(out, "{line}").and_then(|()| out.flush()) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => {
            Err(format!("can't write to standard output: {e}"))
        }
        _ => Ok(()),
    }
}

fn write_output(output: Option<PathBuf>, content: &str) -> Result<(), String> {
    if let Some(path) = output {
        std::fs::write(&path, content).map_err(|e| e.to_string())
    } else {
        print_line(format_args!("{content}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Broken(ErrorKind);

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(self.0.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn output_that_nobody_reads_is_no_error() {
        let mut out = Vec::new();
        write_line(&mut out, format_args!("{}", 1)).unwrap();
        assert_eq!(out, b"1\n");
        assert_eq!(
            write_line(Broken(ErrorKind::BrokenPipe), format_args!("a")),
            Ok(())
        );
        let full = write_line(Broken(ErrorKind::StorageFull), format_args!("a"));
        assert!(full.unwrap_err().contains("standard output"));
    }
}
