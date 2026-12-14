use std::path::PathBuf;
use std::sync::Arc;

use docler::{Document, Error};
use futures::{Stream, StreamExt as _, pin_mut};
use pyo3::IntoPyObjectExt as _;
use pyo3::prelude::*;
use pyo3_async_runtimes::err::RustPanic;
use tokio::sync::{Mutex, mpsc};
use tokio::task::{AbortHandle, JoinError, JoinHandle};

use crate::error::docler_err_to_py;
use crate::model::PyDocument;

/// What a result belongs to: the index of a source, or the path of a file.
#[derive(Debug)]
pub enum Key {
    Index(usize),
    Path(PathBuf),
}

pub type Item = (Key, docler::Result<Document>);

/// Documents as they are converted. Dropping it stops the conversions.
#[pyclass(frozen, module = "docler_rs._docler_rs")]
pub struct Batch {
    running: Arc<Mutex<Running>>,
    abort: AbortHandle,
}

struct Running {
    results: mpsc::Receiver<Item>,
    /// `None` once its end was reported.
    task: Option<JoinHandle<()>>,
}

impl Running {
    /// The next item, or `None` at the end. After a panic the rest is missing: that is an error.
    async fn next(&mut self) -> Result<Option<Item>, JoinError> {
        if let Some(item) = self.results.recv().await {
            return Ok(Some(item));
        }
        if let Some(task) = &mut self.task {
            let end = task.await;
            self.task = None;
            end?;
        }
        Ok(None)
    }
}

impl Batch {
    /// Start the conversions of `run`, which hands its results to the sender (see [`forward`]).
    pub fn spawn<F>(concurrency: usize, run: impl FnOnce(mpsc::Sender<Item>) -> F) -> Self
    where
        F: Future<Output = ()> + Send + 'static,
    {
        // Room for what runs at once: a slow consumer holds back new conversions.
        let (sender, results) = mpsc::channel(concurrency);
        let task = pyo3_async_runtimes::tokio::get_runtime().spawn(run(sender));
        Self {
            abort: task.abort_handle(),
            running: Arc::new(Mutex::new(Running {
                results,
                task: Some(task),
            })),
        }
    }
}

/// Send the items of `stream` until it ends or nobody wants them anymore.
pub async fn forward(stream: impl Stream<Item = Item>, sender: mpsc::Sender<Item>) {
    pin_mut!(stream);
    while let Some(item) = stream.next().await {
        if sender.send(item).await.is_err() {
            break;
        }
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

#[pymethods]
impl Batch {
    /// The next `(key, document or exception)`, or `None` at the end.
    fn next<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let running = Arc::clone(&self.running);
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let item = running.lock().await.next().await;
            let item =
                item.map_err(|err| RustPanic::new_err(format!("conversion failed: {err}")))?;
            Python::attach(|py| item.map(|item| to_py(py, item)).transpose())
        })
    }
}

fn to_py(py: Python<'_>, (key, result): Item) -> PyResult<(Py<PyAny>, Py<PyAny>)> {
    let key = match key {
        Key::Index(index) => index.into_py_any(py)?,
        Key::Path(path) => path.into_py_any(py)?,
    };
    let result = match result {
        Ok(doc) => PyDocument::new(doc).into_py_any(py)?,
        Err(err) => error_value(py, err),
    };
    Ok((key, result))
}

fn error_value(py: Python<'_>, err: Error) -> Py<PyAny> {
    docler_err_to_py(py, err).into_value(py).into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running<F>(run: impl FnOnce(mpsc::Sender<Item>) -> F) -> Running
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let (sender, results) = mpsc::channel(1);
        let task = Some(tokio::spawn(run(sender)));
        Running { results, task }
    }

    fn item() -> Item {
        (Key::Index(0), Err(Error::WrongPassword))
    }

    #[tokio::test]
    async fn ends_after_the_last_item() {
        let mut batch = running(|sender| forward(futures::stream::iter([item()]), sender));
        assert!(batch.next().await.unwrap().is_some());
        assert!(batch.next().await.unwrap().is_none());
        assert!(batch.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_panic_is_not_the_end() {
        let mut batch = running(|sender| async move {
            sender.send(item()).await.unwrap();
            panic!("in a converter");
        });
        assert!(batch.next().await.unwrap().is_some());
        assert!(batch.next().await.unwrap_err().is_panic());
        assert!(batch.next().await.unwrap().is_none());
    }
}
