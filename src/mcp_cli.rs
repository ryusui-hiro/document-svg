//! The transport options of `docsvg mcp`: standard input and output (the
//! default), Streamable HTTP on loopback, and the Responses API bridge.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, bail};
use document_svg::mcp::{McpOptions, ToolPolicy, http, responses};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Transport {
    /// JSON-RPC lines on standard input and output, for an agent that starts
    /// the server itself.
    Stdio,
    /// Streamable HTTP at /mcp, loopback only unless --allow-non-loopback.
    Http,
    /// JSON Lines that turn the tools into Responses API function tools and
    /// run the function_call items an app passes in.
    Responses,
}

#[derive(Debug, Clone, clap::Args)]
pub struct TransportArgs {
    /// How the server is reached.
    #[arg(long, value_enum, default_value = "stdio")]
    transport: Transport,

    /// Offer only the tools that write nothing (plus --allow-tool ones).
    /// The responses bridge always does.
    #[arg(long)]
    read_only: bool,

    /// A writing tool to offer anyway with --read-only or the responses
    /// bridge. Repeat for more.
    #[arg(long = "allow-tool", value_name = "NAME")]
    allow_tools: Vec<String>,

    /// Add _meta["docsvg/sent"] to every tool result: characters, estimated
    /// tokens, pages, pictures and sound it holds.
    #[arg(long)]
    report_size: bool,

    /// http: the address to listen on.
    #[arg(long, value_name = "ADDR", default_value = http::DEFAULT_LISTEN)]
    listen: SocketAddr,

    /// http: allow listening on an address other than 127.0.0.1 or ::1.
    #[arg(long)]
    allow_non_loopback: bool,

    /// http: a file holding the bearer token (else DOCSVG_MCP_TOKEN, else a
    /// new one printed on standard error).
    #[arg(long, value_name = "FILE")]
    token_file: Option<PathBuf>,

    /// http: an Origin to accept besides loopback ones. Repeat for more.
    #[arg(long = "allow-origin", value_name = "ORIGIN")]
    allow_origins: Vec<String>,

    /// http: the largest request body, in bytes.
    #[arg(long, value_name = "BYTES", default_value_t = http::DEFAULT_MAX_BODY)]
    max_body: usize,

    /// http: connections served at once; more are answered 503.
    #[arg(long, value_name = "N", default_value_t = http::DEFAULT_MAX_CONNECTIONS)]
    max_connections: usize,

    /// responses: a JSON Lines log of every call; a call_id in it is answered
    /// from it, not run again. Required with a writing --allow-tool.
    #[arg(long, value_name = "FILE")]
    call_log: Option<PathBuf>,

    /// responses: send pictures (render_svg and others) to the model as
    /// input_image parts instead of leaving them behind.
    #[arg(long)]
    send_images: bool,

    /// responses: send sound (read_motion_video's WAV) to the model as
    /// input_audio parts instead of leaving it behind.
    #[arg(long)]
    send_audio: bool,

    /// responses: the estimated tokens one output may hold.
    #[arg(long, value_name = "N", default_value_t = responses::DEFAULT_MAX_OUTPUT_TOKENS)]
    max_output_tokens: usize,
}

impl TransportArgs {
    pub fn policy(&self) -> ToolPolicy {
        ToolPolicy {
            read_only: self.read_only,
            allow: self.allow_tools.clone(),
            report_size: self.report_size,
        }
    }
}

pub fn run(options: &McpOptions, args: TransportArgs) -> anyhow::Result<()> {
    options
        .policy
        .validate()
        .map_err(|problem| anyhow::anyhow!(problem))?;
    let http_only = args.allow_non_loopback
        || args.token_file.is_some()
        || !args.allow_origins.is_empty()
        || args.listen.to_string() != http::DEFAULT_LISTEN
        || args.max_body != http::DEFAULT_MAX_BODY
        || args.max_connections != http::DEFAULT_MAX_CONNECTIONS;
    let responses_only = args.call_log.is_some()
        || args.send_images
        || args.send_audio
        || args.max_output_tokens != responses::DEFAULT_MAX_OUTPUT_TOKENS;
    if http_only && args.transport != Transport::Http {
        bail!(
            "--listen, --allow-non-loopback, --token-file, --allow-origin, --max-body and --max-connections need --transport http"
        );
    }
    if responses_only && args.transport != Transport::Responses {
        bail!(
            "--call-log, --send-images, --send-audio and --max-output-tokens need --transport responses"
        );
    }
    match args.transport {
        Transport::Stdio => {
            let stdin = std::io::stdin();
            document_svg::mcp::serve(options, stdin.lock(), std::io::stdout().lock())?;
        }
        Transport::Responses => {
            let stdin = std::io::stdin();
            responses::serve(
                options,
                responses::BridgeOptions {
                    call_log: args.call_log,
                    send_images: args.send_images,
                    send_audio: args.send_audio,
                    max_output_tokens: args.max_output_tokens,
                },
                stdin.lock(),
                std::io::stdout().lock(),
            )?;
        }
        Transport::Http => {
            let (token, made) = token(args.token_file.as_ref())?;
            let mut settings = http::HttpOptions::new(args.listen, token.clone());
            settings.allow_non_loopback = args.allow_non_loopback;
            settings.allowed_origins = args.allow_origins;
            settings.max_body = args.max_body;
            settings.max_connections = args.max_connections;
            let server = http::bind(options, settings)?;
            eprintln!("docsvg mcp: Streamable HTTP at {}", server.url()?);
            if made {
                eprintln!("docsvg mcp: bearer token for this run: {token}");
            }
            server.run()?;
        }
    }
    Ok(())
}

/// The bearer token, and whether it was made for this run.
fn token(file: Option<&PathBuf>) -> anyhow::Result<(String, bool)> {
    if let Some(file) = file {
        let text = std::fs::read_to_string(file)
            .with_context(|| format!("reading the token from {}", file.display()))?;
        return Ok((text.trim().to_owned(), false));
    }
    if let Ok(token) = std::env::var("DOCSVG_MCP_TOKEN")
        && !token.trim().is_empty()
    {
        return Ok((token.trim().to_owned(), false));
    }
    Ok((http::new_token()?, true))
}
