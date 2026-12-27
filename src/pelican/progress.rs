//! 活动状态只保留阶段和计数。模型正文、推理片段不进状态接口或历史快照。
use crate::host_calls::{response_event, ModelError, ModelFailure};
use crate::model::PelicanProgress;
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{timeout_at, Instant};

const FIRST_CONTENT: Duration = Duration::from_secs(300);
const IDLE: Duration = Duration::from_secs(180);

#[derive(Debug, Clone)]
pub struct Progress {
    model: Arc<str>,
    started: Instant,
    activity: Arc<Mutex<Activity>>,
}

#[derive(Debug, Clone, Copy)]
struct Activity {
    phase: &'static str,
    updated: Option<Instant>,
    chars: usize,
}

impl Progress {
    pub(crate) fn new(model: &str) -> Self {
        Self {
            model: model.into(),
            started: Instant::now(),
            activity: Arc::new(Mutex::new(Activity {
                phase: "waiting",
                updated: None,
                chars: 0,
            })),
        }
    }

    pub(crate) fn snapshot(&self, cancelling: bool) -> PelicanProgress {
        let activity = *self.activity.lock().unwrap();
        let now = Instant::now();
        PelicanProgress {
            model: self.model.to_string(),
            phase: if cancelling {
                "cancelling"
            } else {
                activity.phase
            }
            .into(),
            elapsed_ms: now.duration_since(self.started).as_millis() as u64,
            idle_ms: now
                .duration_since(activity.updated.unwrap_or(self.started))
                .as_millis() as u64,
            output_chars: activity.chars,
        }
    }

    pub(crate) fn saving(&self, text: Option<&str>) -> i64 {
        let mut activity = self.activity.lock().unwrap();
        activity.phase = "saving";
        // 有些宿主只在完成事件中提供正文；用终态总数替换增量计数，不重复相加。
        if let Some(text) = text {
            activity.chars = text.chars().count();
        }
        self.started.elapsed().as_millis() as i64
    }

    // 只有非空模型增量才能续期，不能让心跳或空事件掩盖停滞。
    fn record(&self, phase: &'static str, chars: usize) {
        let mut activity = self.activity.lock().unwrap();
        activity.updated = Some(Instant::now());
        activity.chars += chars;
        activity.phase = phase;
    }

    // 每次读取前按上一次模型活动计算同一截止点，而非从本次读取重新计时。
    async fn wait<F: Future>(&self, io: F) -> Result<F::Output, ModelError> {
        let activity = *self.activity.lock().unwrap();
        let deadline = match activity.updated {
            Some(last) => last + IDLE,
            None => self.started + FIRST_CONTENT,
        };
        if Instant::now() < deadline {
            if let Ok(result) = timeout_at(deadline, io).await {
                return Ok(result);
            }
        }
        let message = match activity.updated {
            None => "等待 5 分钟仍未收到模型内容，已停止本次测试。".to_owned(),
            Some(_) => format!(
                "连续 3 分钟没有新内容，已停止本次测试（已收 {} 字符）。",
                activity.chars
            ),
        };
        Err(ModelError::other(ModelFailure::Host, message))
    }
}

/// 复用传输层已有的累积缓冲区；跨网络分块只扫描新增字节，整行到齐才解码。
#[derive(Default)]
pub(crate) struct Reader<'a> {
    progress: Option<&'a Progress>,
    scanned: usize,
    line_start: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(progress: Option<&'a Progress>) -> Self {
        Self {
            progress,
            ..Self::default()
        }
    }

    pub(crate) async fn wait<F: Future>(&self, io: F) -> Result<F::Output, ModelError> {
        match self.progress {
            Some(progress) => progress.wait(io).await,
            None => Ok(io.await),
        }
    }

    pub(crate) fn observe(&mut self, buf: &[u8]) -> bool {
        let Some(progress) = self.progress else {
            return false;
        };
        for end in self.scanned..buf.len() {
            if buf[end] != b'\n' {
                continue;
            }
            let line = &buf[self.line_start..end];
            self.line_start = end + 1;
            let Some(event) = std::str::from_utf8(line).ok().and_then(response_event) else {
                continue;
            };
            let delta = event["delta"].as_str().unwrap_or_default();
            match event["type"].as_str().unwrap_or_default() {
                "response.output_text.delta" if !delta.is_empty() => {
                    progress.record("writing", delta.chars().count());
                }
                "response.reasoning_summary_text.delta" | "response.reasoning_text.delta"
                    if !delta.is_empty() =>
                {
                    progress.record("thinking", 0);
                }
                "response.completed" | "response.failed" | "response.incomplete" | "error" => {
                    // 由原有的终态解析器判断成功、失败及回答完整性。
                    return true;
                }
                _ => {}
            }
        }
        self.scanned = buf.len();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::pending;
    use tokio::time::advance;

    #[tokio::test(start_paused = true)]
    async fn fragmented_text_and_idle() {
        let progress = Progress::new("example");
        let mut reader = Reader::new(Some(&progress));
        let mut bytes = Vec::new();
        let frames = concat!(
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"private\"}\r\n\r\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"鹈鹕🚲\"}\r\n\r\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"!\"}\n\n",
        );
        for byte in frames.bytes() {
            bytes.push(byte);
            assert!(!reader.observe(&bytes));
        }
        let snap = progress.snapshot(false);
        assert_eq!(snap.phase, "writing");
        assert_eq!(snap.output_chars, 4);
        let view = serde_json::to_string(&snap).unwrap();
        assert!(!view.contains("鹈鹕") && !view.contains("private"));
        advance(Duration::from_secs(170)).await;
        bytes.extend_from_slice(
            b": heartbeat\n\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"\"}\n\n",
        );
        assert!(!reader.observe(&bytes));
        let err = reader.wait(pending::<()>()).await.unwrap_err();
        assert!(err.message.contains("3 分钟") && err.message.contains("4 字符"));
        assert_eq!(progress.snapshot(false).elapsed_ms, 180_000);
    }

    #[tokio::test(start_paused = true)]
    async fn first_content_deadline() {
        let progress = Progress::new("example");
        let mut reader = Reader::new(Some(&progress));
        advance(Duration::from_secs(290)).await;
        assert!(!reader.observe(b"data: {\"type\":\"response.in_progress\"}\n\n"));
        assert_eq!(progress.snapshot(false).phase, "waiting");
        let err = reader.wait(pending::<()>()).await.unwrap_err();
        assert!(err.message.contains("5 分钟"));
        assert_eq!(progress.snapshot(false).elapsed_ms, 300_000);
    }

    #[tokio::test(start_paused = true)]
    async fn long_stream_uses_real_content() {
        let progress = Progress::new("example");
        let mut reader = Reader::new(Some(&progress));
        let mut bytes = Vec::new();
        advance(Duration::from_secs(230)).await;
        bytes.extend_from_slice(
            b"data: {\"type\":\"response.reasoning_text.delta\",\"delta\":\"thought\"}\n\n",
        );
        assert!(!reader.observe(&bytes));
        assert_eq!(progress.snapshot(false).phase, "thinking");
        assert_eq!(progress.snapshot(false).output_chars, 0);
        for _ in 0..4 {
            reader
                .wait(tokio::time::sleep(Duration::from_secs(155)))
                .await
                .unwrap();
            bytes.extend_from_slice(
                b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"abc\"}\n\n",
            );
            assert!(!reader.observe(&bytes));
        }
        let snap = progress.snapshot(false);
        assert_eq!(snap.output_chars, 12);
        assert_eq!(snap.phase, "writing");
        assert!(snap.elapsed_ms >= 850_000);
        assert_eq!(progress.snapshot(true).phase, "cancelling");
        bytes.extend_from_slice(b"data: {\"type\":\"response.completed\"}\n\n");
        assert!(reader.observe(&bytes));
        progress.saving(Some("abcdefghijkl"));
        assert_eq!(progress.snapshot(false).output_chars, 12);
    }
}
