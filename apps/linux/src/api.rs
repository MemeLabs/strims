// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The frontend API, called from the UI's thread.

use std::fmt;
use std::rc::Rc;

use futures_util::StreamExt;
use prost::Message;
use strims_proto::service::{CallError, Caller, Method, StreamingMethod, UnaryMethod};
use strims_rpc::Client;
use tokio::sync::{mpsc, oneshot};
use tokio::task::spawn_local;

/// Responses a stream holds for a UI that is behind.
const STREAM_BACKLOG: usize = 256;

/// Why a call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    /// The service's error code; 0 is none.
    pub code: i32,
    pub message: String,
}

impl ApiError {
    pub fn new(message: impl Into<String>) -> ApiError {
        ApiError {
            code: 0,
            message: message.into(),
        }
    }
}

impl std::error::Error for ApiError {}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut chars = self.message.chars();
        if let Some(first) = chars.next() {
            write!(f, "{}{}", first.to_uppercase(), chars.as_str())?;
        }
        if self.code != 0 {
            write!(f, " ({})", self.code)?;
        }
        Ok(())
    }
}

impl From<CallError> for ApiError {
    fn from(e: CallError) -> ApiError {
        match e {
            CallError::Remote(e) => ApiError {
                code: e.code,
                message: e.message,
            },
            e => ApiError::new(e.to_string()),
        }
    }
}

/// Work for the thread that holds the connection.
pub(crate) type Job = Box<dyn FnOnce(&Client) + Send>;

/// What a mock answers a call with.
pub enum Reply {
    /// The encoded responses, after which a stream stays open.
    Values(Vec<Vec<u8>>),
    Error(ApiError),
    /// No answer.
    Pending,
}

impl Reply {
    pub fn value(message: &impl Message) -> Reply {
        Reply::Values(vec![message.encode_to_vec()])
    }
}

type Mock = Box<dyn Fn(&str, &[u8]) -> Reply>;

enum Inner {
    Connection(mpsc::UnboundedSender<Job>),
    Mock(Mock),
}

/// A connection to the frontend API. Clones share it.
#[derive(Clone)]
pub struct Api(Rc<Inner>);

/// A server-streaming call's responses. Dropping it cancels the call.
pub struct Events<T> {
    rx: mpsc::Receiver<Result<T, ApiError>>,
    /// Holds a mock's stream open.
    _open: Option<mpsc::Sender<Result<T, ApiError>>>,
}

impl<T> Events<T> {
    /// The next response; `None` once the call ends.
    pub async fn next(&mut self) -> Option<Result<T, ApiError>> {
        self.rx.recv().await
    }
}

fn disconnected() -> ApiError {
    ApiError::new("the node stopped")
}

impl Api {
    pub(crate) fn connection(jobs: mpsc::UnboundedSender<Job>) -> Api {
        Api(Rc::new(Inner::Connection(jobs)))
    }

    /// An API whose calls `answer` answers, given a method's full name and
    /// its encoded request.
    pub fn mock(answer: impl Fn(&str, &[u8]) -> Reply + 'static) -> Api {
        Api(Rc::new(Inner::Mock(Box::new(answer))))
    }

    /// Calls the unary method `M`. The request is sent when this is first
    /// polled; dropping it cancels the call.
    pub async fn call<M: UnaryMethod>(&self, req: M::Request) -> Result<M::Response, ApiError>
    where
        M::Request: Send,
        M::Response: Send,
    {
        match &*self.0 {
            Inner::Connection(jobs) => {
                let (mut tx, rx) = oneshot::channel();
                let job: Job = Box::new(move |client| {
                    let res = client.call_unary::<M>(&req);
                    spawn_local(async move {
                        tokio::select! {
                            biased;
                            () = tx.closed() => {}
                            res = res => {
                                let _ = tx.send(res.map_err(ApiError::from));
                            }
                        }
                    });
                });
                jobs.send(job).map_err(|_| disconnected())?;
                rx.await.map_err(|_| disconnected())?
            }
            Inner::Mock(answer) => match answer(M::NAME, &req.encode_to_vec()) {
                Reply::Values(values) => match values.first() {
                    Some(v) => decode::<M>(v),
                    None => Err(ApiError::new("the call returned nothing")),
                },
                Reply::Error(e) => Err(e),
                Reply::Pending => std::future::pending().await,
            },
        }
    }

    /// Calls the server-streaming method `M`.
    pub fn stream<M: StreamingMethod>(&self, req: M::Request) -> Events<M::Response>
    where
        M::Request: Send,
        M::Response: Send,
    {
        let (tx, rx) = mpsc::channel(STREAM_BACKLOG);
        let mut open = None;
        match &*self.0 {
            Inner::Connection(jobs) => {
                let job: Job = Box::new(move |client| {
                    let stream = client.call_streaming::<M>(&req);
                    spawn_local(async move {
                        let mut stream = match stream.await {
                            Ok(stream) => stream,
                            Err(e) => {
                                let _ = tx.send(Err(e.into())).await;
                                return;
                            }
                        };
                        loop {
                            let item = tokio::select! {
                                biased;
                                () = tx.closed() => return,
                                item = stream.next() => item,
                            };
                            let Some(item) = item else { return };
                            if tx.send(item.map_err(ApiError::from)).await.is_err() {
                                return;
                            }
                        }
                    });
                });
                // A closed connection ends the stream: the job drops `tx`.
                let _ = jobs.send(job);
            }
            Inner::Mock(answer) => {
                match answer(M::NAME, &req.encode_to_vec()) {
                    Reply::Values(values) => {
                        for v in values {
                            let _ = tx.try_send(decode::<M>(&v));
                        }
                    }
                    Reply::Error(e) => {
                        let _ = tx.try_send(Err(e));
                    }
                    Reply::Pending => {}
                }
                open = Some(tx);
            }
        }
        Events { rx, _open: open }
    }
}

fn decode<M: Method>(bytes: &[u8]) -> Result<M::Response, ApiError> {
    M::Response::decode(bytes).map_err(|e| ApiError::new(e.to_string()))
}
