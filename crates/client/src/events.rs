use std::pin::Pin;

use futures_util::{Stream, StreamExt};

use super::*;

/// A stream of sequenced execution events. Store each processed sequence to reconnect with
/// [`Client::events`].
pub type EventStream = Pin<Box<dyn Stream<Item = Result<ExecutionEvent>> + Send>>;
/// Terminal record and captured stdout/stderr for a command observed with [`Client::run`].
/// Output may contain arbitrary binary data.
pub struct RunOutput {
    /// Terminal execution record. Check [`Execution::state`] for success and
    /// [`Execution::output_truncated`] before using the output as complete.
    pub execution: Execution,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Client {
    /// Open the execution event stream after the supplied sequence, or from the beginning with
    /// `None`.
    ///
    /// Events are checked for identity and contiguous sequence numbers. Save the last
    /// processed sequence to reconnect. A clean end of this low-level stream alone
    /// does not establish execution success; look for [`EventKind::Completed`].
    pub async fn events(&self, id: Uuid, after: Option<u64>) -> Result<EventStream> {
        let mut request = self
            .0
            .http
            .get(self.url(&format!("v1/executions/{id}/events"))?)
            .header("accept", "text/event-stream");
        if let Some(after) = after {
            request = request.header("last-event-id", format!("{id}:{after}"));
        }
        let response = Self::checked(request.send().await.map_err(|_| Error::Transport)?).await?;
        if !response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"))
        {
            return Err(Error::Protocol("expected an SSE response"));
        }
        let stream = async_stream::try_stream! {
            let mut incoming=response.bytes_stream();let mut buffer=Vec::new();
            let mut data=String::new();let mut event_id=String::new();let mut kind=String::new();let mut cursor=after.unwrap_or(0);
            while let Some(packet)=incoming.next().await {
                buffer.extend_from_slice(&packet.map_err(|_|Error::Transport)?);
                let mut consumed=0;
                while let Some(end)=buffer[consumed..].iter().position(|byte|*byte==b'\n') {
                    let end=consumed+end;
                    if end-consumed>2*1024*1024 {Err(Error::Protocol("SSE line exceeds limit"))?;}
                    let line=std::str::from_utf8(&buffer[consumed..end]).map_err(|_|Error::Protocol("invalid UTF-8 SSE frame"))?.trim_end_matches('\r');
                    consumed=end+1;
                    if line.is_empty() {
                        if !data.is_empty() {
                            if kind=="error" {Err(Error::Api(serde_json::from_str(&data).map_err(|_|Error::Protocol("invalid stream error"))?))?;}
                            if kind!="execution" {Err(Error::Protocol("unexpected SSE event type"))?;}
                            let event:ExecutionEvent=serde_json::from_str(&data).map_err(|_|Error::Protocol("invalid execution event"))?;
                            if event.execution_id!=id || Some(event.sequence)!=cursor.checked_add(1) || event_id!=format!("{id}:{}",event.sequence){Err(Error::Protocol("event identity or sequence mismatch"))?;}
                            cursor=event.sequence;yield event;
                        }
                        data.clear();event_id.clear();kind.clear();
                    }else if let Some(value)=line.strip_prefix("data:") {
                        if !data.is_empty(){data.push('\n');}data.push_str(value.strip_prefix(' ').unwrap_or(value));
                    }else if let Some(value)=line.strip_prefix("id:") {event_id=value.trim_start().into();}
                    else if let Some(value)=line.strip_prefix("event:") {kind=value.trim_start().into();}
                    if data.len()>2*1024*1024 {Err(Error::Protocol("SSE frame exceeds limit"))?;}
                }
                buffer.drain(..consumed);
                if buffer.len()+data.len()>2*1024*1024 {Err(Error::Protocol("SSE frame exceeds limit"))?;}
            }
            if !buffer.is_empty() || !data.is_empty(){Err(Error::Transport)?;}
        };
        Ok(Box::pin(stream))
    }

    /// Start a command with a generated key and collect its output through completion.
    ///
    /// `Ok` includes failed or cancelled commands. Check [`RunOutput::execution`]
    /// for [`ExecutionState::Succeeded`]. The sandbox stays open for further work.
    ///
    /// # Errors
    ///
    /// An [`Error::UncertainRequest`] supplies the key for [`Client::run_with_key`].
    /// An [`Error::Observation`] or [`Error::Timeout`] supplies the accepted execution ID.
    pub async fn run(&self, sandbox: Uuid, command: &CommandSpec) -> Result<RunOutput> {
        let key = Uuid::new_v4().to_string();
        self.run_with_key(sandbox, command, &key).await
    }

    /// Start or replay a command with `key` and collect its stdout, stderr, and terminal record.
    ///
    /// Reuse exactly the same sandbox, command, and key when the result of submission
    /// is uncertain. Observation resumes from the last event cursor after a stream
    /// interruption and requires explicit completion with confirmed execution cleanup.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UncertainRequest`] for ambiguous submission, [`Error::Observation`]
    /// for observation failures, or [`Error::Timeout`] when the observation budget
    /// (command timeout plus 60 seconds) expires.
    pub async fn run_with_key(
        &self,
        sandbox: Uuid,
        command: &CommandSpec,
        key: &str,
    ) -> Result<RunOutput> {
        let execution = self.start(sandbox, command, key).await?;
        self.observe(
            sandbox,
            execution.id,
            Duration::from_secs(command.timeout_seconds.saturating_add(60)),
            command.max_output_bytes,
        )
        .await
    }

    /// Replay the output of an accepted command, even after restarting the client.
    /// Reconnects use the last verified sequence. No command is submitted or cancelled.
    /// On timeout retain `execution` to observe again or explicitly call [`Self::cancel`].
    pub async fn observe(
        &self,
        sandbox: Uuid,
        execution: Uuid,
        timeout: Duration,
        max_output_bytes: u64,
    ) -> Result<RunOutput> {
        if execution.is_nil()
            || sandbox.is_nil()
            || !(1..=64 * 1024 * 1024).contains(&max_output_bytes)
        {
            return Err(Error::Protocol("invalid execution observation parameters"));
        }
        if timeout.is_zero() {
            return Err(Error::Timeout(execution));
        }
        tokio::time::timeout(timeout, self.collect(sandbox, execution, max_output_bytes))
            .await
            .map_err(|_| Error::Timeout(execution))?
            .map_err(|error| Error::Observation(execution, Box::new(error)))
    }

    async fn collect(&self, sandbox: Uuid, id: Uuid, limit: u64) -> Result<RunOutput> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut cursor = 0;
        for _ in 0..3 {
            let mut stream = match self.events(id, Some(cursor)).await {
                Ok(stream) => stream,
                Err(Error::Transport) => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
                Err(error) => return Err(error),
            };
            while let Some(event) = stream.next().await {
                let event = match event {
                    Ok(event) => event,
                    Err(Error::Transport) => break,
                    Err(error) => return Err(error),
                };
                cursor = event.sequence;
                match event.kind {
                    EventKind::Stdout | EventKind::Stderr => {
                        if event.data["encoding"] != "base64" {
                            return Err(Error::Protocol("unsupported output encoding"));
                        }
                        let bytes = STANDARD
                            .decode(
                                event.data["data"]
                                    .as_str()
                                    .ok_or(Error::Protocol("missing output data"))?,
                            )
                            .map_err(|_| Error::Protocol("invalid output encoding"))?;
                        if (stdout.len() + stderr.len() + bytes.len()) as u64 > limit {
                            return Err(Error::Protocol("output exceeds requested limit"));
                        }
                        if event.kind == EventKind::Stdout {
                            stdout.extend(bytes);
                        } else {
                            stderr.extend(bytes);
                        }
                    }
                    EventKind::Completed => {
                        let execution: Execution = serde_json::from_value(event.data)
                            .map_err(|_| Error::Protocol("invalid completion result"))?;
                        if execution.id != id || execution.sandbox_id != sandbox {
                            return Err(Error::Protocol("completion identity mismatch"));
                        }
                        validate_terminal_execution(&execution)?;
                        return Ok(RunOutput {
                            execution,
                            stdout,
                            stderr,
                        });
                    }
                    _ => {}
                }
            }
            // EOF is not success. Reconnect to the persisted cursor before giving up.
        }
        Err(Error::Protocol(
            "event stream ended before an explicit terminal result",
        ))
    }
}
