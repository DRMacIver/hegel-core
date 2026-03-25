//! PyO3 bindings for the protocol layer.
//!
//! Exposes Connection and Channel to Python with an interface compatible
//! with the Python protocol classes in hegel.protocol.

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

use pyo3::exceptions::{PyConnectionError, PyTimeoutError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyModule};

use crate::protocol::channel::{Channel, ChannelError};
use crate::protocol::connection::Connection;
use crate::protocol::packet::Packet;

/// Python wrapper for a Rust Connection.
#[pyclass(name = "Connection")]
pub struct PyConnection {
    inner: Option<Connection>,
}

#[pymethods]
impl PyConnection {
    #[new]
    #[pyo3(signature = (transport, *, name=None))]
    fn new(transport: &Bound<'_, PyAny>, name: Option<String>) -> PyResult<Self> {
        // Extract reader/writer from the Python transport object.
        // The transport has recv(n) and sendall(data) methods.
        // We wrap it in a Python-backed reader/writer.
        let transport_clone = transport.clone().unbind();
        let transport_clone2 = transport.clone().unbind();

        let reader = PythonReader {
            transport: transport_clone,
        };
        let writer = PythonWriter {
            transport: transport_clone2,
        };

        let conn = Connection::new(
            Box::new(reader),
            Box::new(writer),
            name,
        );

        Ok(Self { inner: Some(conn) })
    }

    fn receive_handshake(&mut self) -> PyResult<()> {
        let conn = self.inner.as_mut().ok_or(PyValueError::new_err("Connection closed"))?;
        conn.receive_handshake()
            .map(|_channel| ()) // discard the channel; Python manages its own
            .map_err(|e| PyConnectionError::new_err(e.to_string()))
    }

    #[getter]
    fn control_channel(&mut self) -> PyResult<PyChannel> {
        let conn = self.inner.as_mut().ok_or(PyValueError::new_err("Connection closed"))?;
        let channel = conn.control_channel();
        Ok(PyChannel { inner: Some(channel) })
    }

    #[pyo3(signature = (*, role=None))]
    fn new_channel(&self, role: Option<String>) -> PyResult<PyChannel> {
        let conn = self.inner.as_ref().ok_or(PyValueError::new_err("Connection closed"))?;
        let channel = conn.new_channel(role);
        Ok(PyChannel { inner: Some(channel) })
    }

    #[pyo3(signature = (channel_id, *, role=None))]
    fn register_client_channel(&self, channel_id: u32, role: Option<String>) -> PyResult<PyChannel> {
        let conn = self.inner.as_ref().ok_or(PyValueError::new_err("Connection closed"))?;
        let channel = conn.register_client_channel(channel_id, role);
        Ok(PyChannel { inner: Some(channel) })
    }

    fn close(&mut self) -> PyResult<()> {
        if let Some(conn) = &self.inner {
            conn.close();
        }
        Ok(())
    }

    #[getter]
    fn running(&self) -> bool {
        self.inner.as_ref().is_some_and(|c| c.running())
    }

    #[getter]
    fn channels(&self) -> PyResult<Py<PyDict>> {
        // Return an empty dict — the Python code accesses this for debug printing
        // but we don't need to expose the full channel map
        Python::attach(|py| Ok(PyDict::new(py).unbind()))
    }

    #[getter]
    fn name(&self) -> Option<String> {
        // Return the connection name for debug printing
        Some("Server".to_string())
    }
}

/// Python wrapper for a Rust Channel.
#[pyclass(name = "Channel")]
pub struct PyChannel {
    inner: Option<Channel>,
}

#[pymethods]
impl PyChannel {
    #[getter]
    fn channel_id(&self) -> PyResult<u32> {
        let ch = self.inner.as_ref().ok_or(PyValueError::new_err("Channel closed"))?;
        Ok(ch.channel_id())
    }

    /// Send a CBOR-encoded request and return a PendingRequest.
    ///
    /// `payload` is a Python dict that will be CBOR-encoded.
    fn send_request(&self, py: Python<'_>, payload: &Bound<'_, PyAny>) -> PyResult<PyPendingRequest> {
        let ch = self.inner.as_ref().ok_or(PyValueError::new_err("Channel closed"))?;

        // Use Python's cbor2 to encode the payload
        let cbor2 = py.import("cbor2")?;
        let encoded: Vec<u8> = cbor2.call_method1("dumps", (payload,))?.extract()?;

        let packet = ch.write_request(encoded).map_err(channel_err_to_py)?;
        Ok(PyPendingRequest {
            channel: self.inner.as_ref().map(|c| c.inner.clone()),
            message_id: packet.message_id,
            consumed: false,
        })
    }

    /// Handle incoming requests until `until()` returns True.
    ///
    /// Calls `handler(message)` for each request, where message is a
    /// CBOR-decoded Python dict.
    #[pyo3(signature = (handler, *, until))]
    fn handle_requests(
        &self,
        py: Python<'_>,
        handler: &Bound<'_, PyAny>,
        until: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let ch = self.inner.as_ref().ok_or(PyValueError::new_err("Channel closed"))?;
        let cbor2 = py.import("cbor2")?;
        let timeout = crate::protocol::channel::channel_timeout();

        loop {
            // Check until condition
            let done: bool = until.call0()?.extract()?;
            if done {
                break;
            }

            // Read next request
            let packet = ch.read_request(Some(timeout)).map_err(channel_err_to_py)?;

            // Decode CBOR
            let message = cbor2.call_method1("loads", (PyBytes::new(py, &packet.payload),))?;

            // Call handler
            match handler.call1((&message,)) {
                Ok(result) => {
                    // Encode result as CBOR reply
                    let reply_map = PyDict::new(py);
                    reply_map.set_item("result", &result)?;
                    let encoded: Vec<u8> = cbor2.call_method1("dumps", (&reply_map,))?.extract()?;
                    ch.write_reply_bytes(packet.message_id, encoded).map_err(channel_err_to_py)?;
                }
                Err(e) => {
                    // Send error reply
                    let error_str = e.to_string();
                    let error_type = e.get_type(py).name()?.to_string();
                    ch.write_reply_error(packet.message_id, &error_str, &error_type)
                        .map_err(channel_err_to_py)?;

                    // Propagate non-Exception errors (like StopTest which is BaseException)
                    if !e.is_instance_of::<pyo3::exceptions::PyException>(py) {
                        return Err(e);
                    }
                }
            }
        }

        Ok(())
    }

    /// Read a request packet.
    #[pyo3(signature = (*, timeout=None))]
    fn read_request(&self, timeout: Option<f64>) -> PyResult<PyPacket> {
        let ch = self.inner.as_ref().ok_or(PyValueError::new_err("Channel closed"))?;
        let dur = timeout.map(Duration::from_secs_f64);
        let packet = ch.read_request(dur).map_err(channel_err_to_py)?;
        Ok(PyPacket {
            channel_id: packet.channel_id,
            message_id: packet.message_id,
            is_reply: packet.is_reply,
            payload_bytes: packet.payload,
        })
    }

    /// Write a CBOR reply with {"result": value}.
    fn write_reply(&self, py: Python<'_>, message_id: u32, value: &Bound<'_, PyAny>) -> PyResult<()> {
        let ch = self.inner.as_ref().ok_or(PyValueError::new_err("Channel closed"))?;
        let cbor2 = py.import("cbor2")?;
        let reply_map = PyDict::new(py);
        reply_map.set_item("result", value)?;
        let encoded: Vec<u8> = cbor2.call_method1("dumps", (&reply_map,))?.extract()?;
        ch.write_reply_bytes(message_id, encoded).map_err(channel_err_to_py)
    }

    /// Write a CBOR error reply.
    #[pyo3(signature = (message_id, *, error, error_type))]
    fn write_reply_error(&self, message_id: u32, error: &str, error_type: &str) -> PyResult<()> {
        let ch = self.inner.as_ref().ok_or(PyValueError::new_err("Channel closed"))?;
        ch.write_reply_error(message_id, error, error_type).map_err(channel_err_to_py)
    }

    /// Write raw bytes as a reply.
    fn write_reply_bytes(&self, message_id: u32, payload: &[u8]) -> PyResult<()> {
        let ch = self.inner.as_ref().ok_or(PyValueError::new_err("Channel closed"))?;
        ch.write_reply_bytes(message_id, payload.to_vec()).map_err(channel_err_to_py)
    }

    fn close(&self) -> PyResult<()> {
        if let Some(ch) = &self.inner {
            ch.close();
        }
        Ok(())
    }

    #[getter]
    fn closed(&self) -> bool {
        self.inner.as_ref().map_or(true, |ch| *ch.inner.closed.lock().unwrap())
    }

    fn __repr__(&self) -> String {
        match &self.inner {
            Some(ch) => format!("{ch}"),
            None => "Channel(closed)".to_string(),
        }
    }

    /// Needed by Python code that accesses channel.connection
    #[getter]
    fn connection(&self) -> PyResult<Py<PyDict>> {
        Python::attach(|py| {
            let is_running = self.inner.as_ref()
                .map_or(false, |ch| ch.inner.connection.running());
            let obj = PyDict::new(py);
            obj.set_item("running", is_running)?;
            Ok(obj.unbind())
        })
    }
}

/// Python wrapper for PendingRequest.
#[pyclass(name = "PendingRequest")]
pub struct PyPendingRequest {
    channel: Option<Arc<crate::protocol::channel::ChannelInner>>,
    message_id: u32,
    consumed: bool,
}

#[pymethods]
impl PyPendingRequest {
    fn get(&mut self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        if self.consumed {
            return Err(PyValueError::new_err("PendingRequest already consumed"));
        }
        self.consumed = true;

        let channel_inner = self.channel.as_ref().ok_or(PyValueError::new_err("No channel"))?;

        // Read reply
        let packet = channel_inner.read_reply(self.message_id).map_err(channel_err_to_py)?;

        // Decode CBOR
        let cbor2 = py.import("cbor2")?;
        let payload = cbor2.call_method1("loads", (PyBytes::new(py, &packet.payload),))?;

        // Check for error
        if let Ok(error) = payload.get_item("error") {
            let error_type = payload.get_item("type")
                .map(|t| t.to_string())
                .unwrap_or_default();
            let error_msg = error.to_string();

            // Import the RequestError class from hegel protocol
            let utils = py.import("hegel.protocol.utils")?;
            let request_error_cls = utils.getattr("RequestError")?;
            let kwargs = PyDict::new(py);
            kwargs.set_item("error_type", error_type)?;
            let exc = request_error_cls.call((error_msg,), Some(&kwargs))?;
            return Err(PyErr::from_value(exc));
        }

        // Return "result" field
        match payload.get_item("result") {
            Ok(result) => Ok(result.unbind()),
            Err(_) => Ok(payload.unbind()),
        }
    }
}

/// Python wrapper for a Packet (returned by read_request).
#[pyclass(name = "Packet")]
pub struct PyPacket {
    #[pyo3(get)]
    channel_id: u32,
    #[pyo3(get)]
    message_id: u32,
    #[pyo3(get)]
    is_reply: bool,
    payload_bytes: Vec<u8>,
}

#[pymethods]
impl PyPacket {
    #[getter]
    fn payload<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.payload_bytes)
    }
}

/// Convert a ChannelError to a Python exception.
fn channel_err_to_py(e: ChannelError) -> PyErr {
    match e {
        ChannelError::ConnectionClosed => PyConnectionError::new_err("Connection closed"),
        ChannelError::Timeout(d) => PyTimeoutError::new_err(format!(
            "Timed out after {d:?} waiting for a message"
        )),
        ChannelError::Io(e) => PyConnectionError::new_err(e.to_string()),
        ChannelError::Request(e) => PyValueError::new_err(format!("{e}")),
        ChannelError::AlreadyConsumed => PyValueError::new_err("Already consumed"),
    }
}

/// Reader that delegates to a Python transport's recv() method.
struct PythonReader {
    transport: Py<PyAny>,
}

impl Read for PythonReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        Python::attach(|gil| -> std::io::Result<usize> {
            let result = self.transport.call_method1(gil, "recv", (buf.len(),))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
            let data: Vec<u8> = result.extract::<Vec<u8>>(gil)
                .map_err(|e: PyErr| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
            if data.is_empty() {
                return Ok(0);
            }
            let n = data.len().min(buf.len());
            buf[..n].copy_from_slice(&data[..n]);
            Ok(n)
        })
    }
}

// Safety: PythonReader only accesses Py<PyAny> through GIL-holding calls
unsafe impl Send for PythonReader {}

/// Writer that delegates to a Python transport's sendall() method.
struct PythonWriter {
    transport: Py<PyAny>,
}

impl Write for PythonWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Python::attach(|gil| -> std::io::Result<usize> {
            self.transport.call_method1(gil, "sendall", (PyBytes::new(gil, buf),))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
            Ok(buf.len())
        })
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

unsafe impl Send for PythonWriter {}

/// Register protocol classes in the given Python module.
pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyConnection>()?;
    m.add_class::<PyChannel>()?;
    m.add_class::<PyPendingRequest>()?;
    m.add_class::<PyPacket>()?;
    Ok(())
}
