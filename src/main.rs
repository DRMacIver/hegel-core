use std::io::{Read, Write};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;

use clap::Parser;
use pyo3::prelude::*;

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

    // Capture the real stdout/stdin fds for protocol I/O before redirecting.
    let protocol_in_fd = unsafe { libc::dup(0) };
    let protocol_out_fd = unsafe { libc::dup(1) };

    // Redirect fd 1 to stderr so any stray writes go to stderr
    unsafe { libc::dup2(2, 1) };

    if verbosity == "verbose" || verbosity == "debug" {
        eprintln!("Running in stdio mode");
    }

    run_server(protocol_in_fd, protocol_out_fd, verbosity);
}

fn run_server_socket(socket_path: &PathBuf, verbosity: &str) {
    if verbosity == "debug" {
        unsafe { std::env::set_var("HEGEL_PROTOCOL_DEBUG", "1") };
    }

    // Clean up any existing socket before starting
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

    // Don't close the stream - we passed the fds
    std::mem::forget(stream);

    run_server(reader_fd, writer_fd, verbosity);
}

/// Main dispatch.
///
/// - HEGEL_PROTOCOL_TEST_MODE: use the Rust test server
/// - HEGEL_USE_PYTHON=1: use the Python server via PyO3
/// - Otherwise: use the Rust server (default)
fn run_server(reader_fd: i32, writer_fd: i32, verbosity: &str) {
    let test_mode = std::env::var("HEGEL_PROTOCOL_TEST_MODE").ok();
    // Default to Python server until the Rust server handles concurrent tests.
    // Set HEGEL_USE_RUST=1 to use the Rust server.
    let use_python = std::env::var("HEGEL_USE_RUST").is_err();

    if let Some(mode) = test_mode {
        // Use the Rust test server directly
        let reader: Box<dyn Read + Send> =
            Box::new(unsafe { std::fs::File::from_raw_fd(reader_fd) });
        let writer: Box<dyn Write + Send> =
            Box::new(unsafe { std::fs::File::from_raw_fd(writer_fd) });

        let mut connection = hegel_core::protocol::connection::Connection::new(
            reader,
            writer,
            Some("Server".to_string()),
        );
        hegel_core::test_server::run_test_server(&mut connection, &mode);
    } else if use_python {
        // Bridge to Python for the full server (fallback)
        run_with_python(reader_fd, writer_fd, verbosity);
    } else {
        // Use the Rust server
        let reader: Box<dyn Read + Send> =
            Box::new(unsafe { std::fs::File::from_raw_fd(reader_fd) });
        let writer: Box<dyn Write + Send> =
            Box::new(unsafe { std::fs::File::from_raw_fd(writer_fd) });

        let mut connection = hegel_core::protocol::connection::Connection::new(
            reader,
            writer,
            Some("Server".to_string()),
        );
        hegel_core::server::run_server_on_connection(&mut connection);
    }
}

/// Bridge to the Python server via PyO3.
fn run_with_python(reader_fd: i32, writer_fd: i32, verbosity: &str) {
    Python::attach(|py| {
        run_python_server(py, reader_fd, writer_fd, verbosity).unwrap_or_else(|e| {
            e.print(py);
            std::process::exit(1);
        });
    });
}

fn run_python_server(
    py: Python<'_>,
    reader_fd: i32,
    writer_fd: i32,
    verbosity: &str,
) -> PyResult<()> {
    // Add src/ to Python path so it can find hegel and hegel_hypothesis
    let sys = py.import("sys")?;
    let path = sys.getattr("path")?;
    let src_dir = find_python_src_dir();
    path.call_method1("insert", (0, &src_dir))?;

    // Register Rust types in the Python interpreter
    hegel_core::pymodule::register_module(py)?;

    // Set hypothesis home dir
    let config = py.import("hegel_hypothesis.configuration")?;
    config.call_method1("set_hypothesis_home_dir", (".hegel",))?;

    // Create a Python transport from the raw fds, then use the Python
    // Connection class. The Rust protocol layer can't be used here due to
    // GIL deadlock: the reader thread needs the GIL to call recv(), but
    // the main thread holds it. Will be used once the full engine is Rust.
    let transport = create_python_transport(py, reader_fd, writer_fd)?;

    let connection_mod = py.import("hegel.protocol.connection")?;
    let kwargs = pyo3::types::PyDict::new(py);
    kwargs.set_item("name", "Server")?;
    let connection = connection_mod
        .getattr("Connection")?
        .call((transport,), Some(&kwargs))?;

    let server = py.import("hegel.server")?;
    server.call_method1("run_server_on_connection", (&connection,))?;

    if verbosity == "verbose" || verbosity == "debug" {
        eprintln!("Client disconnected");
    }

    Ok(())
}

/// Create a Python transport object that wraps raw file descriptors.
fn create_python_transport(
    py: Python<'_>,
    reader_fd: i32,
    writer_fd: i32,
) -> PyResult<Bound<'_, PyAny>> {
    let code = c"
import os, contextlib

class RustTransport:
    def __init__(self, reader_fd, writer_fd):
        self._reader = os.fdopen(reader_fd, 'rb')
        self._writer = os.fdopen(writer_fd, 'wb', buffering=0)

    def recv(self, n):
        data = self._reader.read(n)
        if data is None:
            return b''
        return data

    def sendall(self, data):
        self._writer.write(data)
        self._writer.flush()

    def settimeout(self, timeout):
        pass

    def shutdown(self, how):
        pass

    def close(self):
        with contextlib.suppress(OSError):
            self._writer.close()
        with contextlib.suppress(OSError):
            self._reader.close()
";
    let main_dict = py
        .import("__main__")?
        .getattr("__dict__")?
        .downcast_into::<pyo3::types::PyDict>()?;
    py.run(code, Some(&main_dict), None)?;
    let transport_cls = main_dict
        .get_item("RustTransport")?
        .expect("RustTransport not defined");
    transport_cls.call1((reader_fd, writer_fd))
}

/// Find the Python src/ directory.
fn find_python_src_dir() -> String {
    if std::path::Path::new("src/hegel").exists() {
        return "src".to_string();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let src = parent.join("../../src");
            if src.join("hegel").exists() {
                return src.to_string_lossy().to_string();
            }
        }
    }
    "src".to_string()
}

use std::os::fd::FromRawFd;
