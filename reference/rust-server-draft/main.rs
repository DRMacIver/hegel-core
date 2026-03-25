use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;

use clap::Parser;

/// Hegel test server - universal property-based testing protocol.
#[derive(Parser)]
#[command(name = "hegel", version, about)]
struct Cli {
    /// Unix socket path to bind to.
    socket_path: Option<PathBuf>,

    /// Use stdin/stdout for protocol communication instead of a Unix socket.
    #[arg(long)]
    stdio: bool,

    /// Verbosity level.
    #[arg(long, default_value = "normal")]
    verbosity: String,
}

fn main() {
    let cli = Cli::parse();

    if cli.stdio {
        if cli.socket_path.is_some() {
            eprintln!("Error: Cannot specify a socket path with --stdio.");
            std::process::exit(1);
        }
        run_server_stdio(&cli.verbosity);
    } else {
        let socket_path = match cli.socket_path {
            Some(path) => path,
            None => {
                eprintln!("Error: Socket path is required when not using --stdio.");
                std::process::exit(1);
            }
        };
        run_server_socket(&socket_path, &cli.verbosity);
    }
}

fn run_server_stdio(verbosity: &str) {
    if verbosity == "debug" {
        unsafe { std::env::set_var("HEGEL_PROTOCOL_DEBUG", "1") };
    }

    let protocol_in_fd = unsafe { libc::dup(0) };
    let protocol_out_fd = unsafe { libc::dup(1) };
    unsafe { libc::dup2(2, 1) };

    if verbosity == "verbose" || verbosity == "debug" {
        eprintln!("Running in stdio mode");
    }

    run_server(protocol_in_fd, protocol_out_fd);
}

fn run_server_socket(socket_path: &PathBuf, verbosity: &str) {
    if verbosity == "debug" {
        unsafe { std::env::set_var("HEGEL_PROTOCOL_DEBUG", "1") };
    }

    let _ = std::fs::remove_file(socket_path);

    let listener = std::os::unix::net::UnixListener::bind(socket_path).unwrap_or_else(|e| {
        eprintln!("Error binding to {}: {e}", socket_path.display());
        std::process::exit(1);
    });

    if verbosity == "verbose" || verbosity == "debug" {
        eprintln!("Listening on {}", socket_path.display());
    }

    let (stream, _) = listener.accept().unwrap_or_else(|e| {
        eprintln!("Error accepting connection: {e}");
        std::process::exit(1);
    });

    if verbosity == "verbose" || verbosity == "debug" {
        eprintln!("Client connected");
    }

    let reader_fd = stream.as_raw_fd();
    let writer_fd = unsafe { libc::dup(reader_fd) };
    std::mem::forget(stream);

    run_server(reader_fd, writer_fd);
}

fn run_server(reader_fd: i32, writer_fd: i32) {
    let reader: Box<dyn Read + Send> =
        Box::new(unsafe { std::fs::File::from_raw_fd(reader_fd) });
    let writer: Box<dyn Write + Send> =
        Box::new(unsafe { std::fs::File::from_raw_fd(writer_fd) });

    let mut connection = hegel_core::protocol::connection::Connection::new(
        reader,
        writer,
        Some("Server".to_string()),
    );

    let test_mode = std::env::var("HEGEL_PROTOCOL_TEST_MODE").ok();
    if let Some(mode) = test_mode {
        hegel_core::test_server::run_test_server(&mut connection, &mode);
    } else {
        hegel_core::server::run_server_on_connection(&mut connection);
    }
}
