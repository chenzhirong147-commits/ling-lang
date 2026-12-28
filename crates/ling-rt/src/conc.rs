use crate::{
    clone_runtime_snapshot, init_runtime_from_snapshot, invoke_closure_val, LingVal,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

static NEXT_ID: AtomicI64 = AtomicI64::new(1);
static SELECT_CURSOR: AtomicUsize = AtomicUsize::new(0);

static TASKS: OnceLock<Mutex<HashMap<i64, JoinHandle<Result<LingVal, String>>>>> = OnceLock::new();

/// 全局通道状态变更条件变量：每次发送或关闭通道时递增世代并广播唤醒阻塞中的 `选择通道`
static CHAN_NOTIFY: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();

fn chan_notify_pair() -> &'static (Mutex<u64>, Condvar) {
    CHAN_NOTIFY.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

fn notify_channel_event() {
    let (lock, cvar) = chan_notify_pair();
    if let Ok(mut gen) = lock.lock() {
        *gen = gen.wrapping_add(1);
        cvar.notify_all();
    }
}

enum ChanSender {
    Unbounded(Sender<LingVal>),
    Bounded(SyncSender<LingVal>),
}

impl ChanSender {
    fn send(&self, val: LingVal) -> bool {
        match self {
            ChanSender::Unbounded(tx) => tx.send(val).is_ok(),
            ChanSender::Bounded(tx) => tx.send(val).is_ok(),
        }
    }
}

struct ChannelEntry {
    sender: Option<ChanSender>,
    receiver: Arc<Mutex<Receiver<LingVal>>>,
}

static CHANNELS: OnceLock<Mutex<HashMap<i64, ChannelEntry>>> = OnceLock::new();

fn tasks_table() -> &'static Mutex<HashMap<i64, JoinHandle<Result<LingVal, String>>>> {
    TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn channels_table() -> &'static Mutex<HashMap<i64, ChannelEntry>> {
    CHANNELS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cleanup_if_closed(ch_id: i64) {
    if let Ok(mut guard) = channels_table().lock() {
        if guard.get(&ch_id).is_some_and(|e| e.sender.is_none()) {
            guard.remove(&ch_id);
        }
    }
}

/// 启动并发任务（在独立线程中执行闭包或具名函数，自带隔离运行时上下文与退出自动内存回收）
pub fn spawn_task(callee: LingVal, args: Vec<LingVal>) -> Result<i64, String> {
    let snapshot = clone_runtime_snapshot()
        .ok_or_else(|| "启动任务失败：当前线程运行时未初始化".to_string())?;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let handle = thread::spawn(move || {
        init_runtime_from_snapshot(snapshot);
        invoke_closure_val(&callee, &args)
    });
    if let Ok(mut guard) = tasks_table().lock() {
        guard.insert(id, handle);
    }
    Ok(id)
}

/// 阻塞等待并发任务完成并取回返回值
pub fn await_task(task_id: i64) -> Result<LingVal, String> {
    let handle_opt = tasks_table()
        .lock()
        .ok()
        .and_then(|mut g| g.remove(&task_id));
    let Some(handle) = handle_opt else {
        return Err(format!("无效或已等待过的任务句柄: {}", task_id));
    };
    match handle.join() {
        Ok(res) => res,
        Err(_) => Err(format!("并发任务 {} 发生线程崩溃", task_id)),
    }
}

/// 非阻塞检查并发任务是否已完成
pub fn task_is_done(task_id: i64) -> bool {
    tasks_table()
        .lock()
        .ok()
        .and_then(|g| g.get(&task_id).map(|h| h.is_finished()))
        .unwrap_or(true)
}

/// 创建跨线程安全消息通道（capacity > 0 为有界同步通道，否则为无界通道）
pub fn channel_new(capacity: i64) -> i64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (sender, receiver) = if capacity > 0 {
        let (tx, rx) = mpsc::sync_channel(capacity as usize);
        (ChanSender::Bounded(tx), rx)
    } else {
        let (tx, rx) = mpsc::channel();
        (ChanSender::Unbounded(tx), rx)
    };
    if let Ok(mut guard) = channels_table().lock() {
        guard.insert(
            id,
            ChannelEntry {
                sender: Some(sender),
                receiver: Arc::new(Mutex::new(receiver)),
            },
        );
    }
    id
}

/// 向通道发送任意 LingVal 值（克隆后安全跨线程传递），成功发送后唤醒等待中的 `选择通道`
pub fn channel_send(ch_id: i64, val: LingVal) -> bool {
    // 为避免有界通道阻塞时占住全局表锁，先取出克隆句柄再发送
    let sender_clone = channels_table().lock().ok().and_then(|g| {
        g.get(&ch_id).and_then(|entry| match &entry.sender {
            Some(ChanSender::Unbounded(tx)) => Some(ChanSender::Unbounded(tx.clone())),
            Some(ChanSender::Bounded(tx)) => Some(ChanSender::Bounded(tx.clone())),
            None => None,
        })
    });
    match sender_clone {
        Some(tx) => {
            let ok = tx.send(val);
            if ok {
                notify_channel_event();
            }
            ok
        }
        None => false,
    }
}

/// 从通道阻塞接收下一个消息（若通道已关闭且为空则返回 LingVal::Null，并回收通道表条目）
pub fn channel_recv(ch_id: i64) -> LingVal {
    let rx_arc = channels_table()
        .lock()
        .ok()
        .and_then(|g| g.get(&ch_id).map(|e| Arc::clone(&e.receiver)));
    let Some(rx_arc) = rx_arc else {
        return LingVal::Null;
    };
    let Ok(rx) = rx_arc.lock() else {
        return LingVal::Null;
    };
    match rx.recv() {
        Ok(v) => v,
        Err(_) => {
            drop(rx);
            cleanup_if_closed(ch_id);
            LingVal::Null
        }
    }
}

/// 非阻塞尝试从通道接收消息（空或关闭时立即返回 LingVal::Null；已断开时回收通道表条目）
pub fn channel_try_recv(ch_id: i64) -> LingVal {
    match try_recv_status(ch_id) {
        PollStatus::Got(v) => v,
        PollStatus::Empty | PollStatus::Closed => LingVal::Null,
    }
}

/// 带超时从通道接收消息（timeout_ms <= 0 等价于非阻塞尝试接收；超时或通道关闭返回 LingVal::Null）
pub fn channel_recv_timeout(ch_id: i64, timeout_ms: i64) -> LingVal {
    if timeout_ms <= 0 {
        return channel_try_recv(ch_id);
    }
    let rx_arc = channels_table()
        .lock()
        .ok()
        .and_then(|g| g.get(&ch_id).map(|e| Arc::clone(&e.receiver)));
    let Some(rx_arc) = rx_arc else {
        return LingVal::Null;
    };
    let Ok(rx) = rx_arc.lock() else {
        return LingVal::Null;
    };
    match rx.recv_timeout(Duration::from_millis(timeout_ms as u64)) {
        Ok(v) => v,
        Err(RecvTimeoutError::Timeout) => LingVal::Null,
        Err(RecvTimeoutError::Disconnected) => {
            drop(rx);
            cleanup_if_closed(ch_id);
            LingVal::Null
        }
    }
}

enum PollStatus {
    Got(LingVal),
    Empty,
    Closed,
}

fn try_recv_status(ch_id: i64) -> PollStatus {
    let rx_arc = channels_table()
        .lock()
        .ok()
        .and_then(|g| g.get(&ch_id).map(|e| Arc::clone(&e.receiver)));
    let Some(rx_arc) = rx_arc else {
        return PollStatus::Closed;
    };
    let Ok(rx) = rx_arc.lock() else {
        return PollStatus::Empty;
    };
    match rx.try_recv() {
        Ok(v) => PollStatus::Got(v),
        Err(TryRecvError::Empty) => PollStatus::Empty,
        Err(TryRecvError::Disconnected) => {
            drop(rx);
            cleanup_if_closed(ch_id);
            PollStatus::Closed
        }
    }
}

fn make_select_result(ready: bool, idx: i64, ch_id: i64, val: LingVal, status: &str) -> LingVal {
    let mut m = HashMap::new();
    m.insert("就绪".to_string(), LingVal::Bool(ready));
    m.insert("索引".to_string(), LingVal::Int(idx));
    m.insert("通道".to_string(), LingVal::Int(ch_id));
    m.insert("值".to_string(), val);
    m.insert("状态".to_string(), LingVal::str(status));
    LingVal::map(m)
}

/// 多通道并发 `select` 多路复用：
/// - `ch_ids`：待监听通道句柄列表（轮转起始位保证多通道同时就绪时的公平性，避免通道 0 饥饿）
/// - `timeout_ms`：`< 0` 永久阻塞直到任一通道就绪或全部关闭；`== 0` 立即非阻塞轮询；`> 0` 最多等待指定毫秒
/// - 返回标准映射：`{"就绪": 布尔, "索引": 整数, "通道": 整数, "值": 任意, "状态": "命中"|"超时"|"已关闭"}`
pub fn channel_select(ch_ids: &[i64], timeout_ms: i64) -> LingVal {
    let n = ch_ids.len();
    if n == 0 {
        if timeout_ms > 0 {
            thread::sleep(Duration::from_millis(timeout_ms as u64));
            return make_select_result(false, -1, 0, LingVal::Null, "超时");
        }
        return make_select_result(false, -1, 0, LingVal::Null, if timeout_ms == 0 { "超时" } else { "已关闭" });
    }

    let deadline = if timeout_ms > 0 {
        Some(Instant::now() + Duration::from_millis(timeout_ms as u64))
    } else {
        None
    };

    let (lock, cvar) = chan_notify_pair();

    loop {
        // 先记录当前事件世代，避免在扫描与睡眠之间丢失并发发送唤醒
        let snap = lock.lock().map(|g| *g).unwrap_or(0);
        let start = SELECT_CURSOR.fetch_add(1, Ordering::Relaxed) % n;
        let mut all_closed = true;

        for offset in 0..n {
            let idx = (start + offset) % n;
            let ch_id = ch_ids[idx];
            match try_recv_status(ch_id) {
                PollStatus::Got(v) => {
                    return make_select_result(true, idx as i64, ch_id, v, "命中");
                }
                PollStatus::Empty => {
                    all_closed = false;
                }
                PollStatus::Closed => {}
            }
        }

        if all_closed {
            return make_select_result(false, -1, 0, LingVal::Null, "已关闭");
        }

        if timeout_ms == 0 {
            return make_select_result(false, -1, 0, LingVal::Null, "超时");
        }

        let Ok(guard) = lock.lock() else {
            return make_select_result(false, -1, 0, LingVal::Null, "超时");
        };
        if *guard != snap {
            // 扫描期间已有新事件到达，立即重扫
            continue;
        }

        if let Some(dl) = deadline {
            let now = Instant::now();
            if now >= dl {
                return make_select_result(false, -1, 0, LingVal::Null, "超时");
            }
            let remain = dl.saturating_duration_since(now);
            drop(cvar.wait_timeout_while(guard, remain, |g| *g == snap));
        } else {
            drop(cvar.wait_while(guard, |g| *g == snap));
        }
    }
}

/// 关闭通道发送端，使接收循环在消费完缓冲消息后自然退出，并唤醒等待中的 `选择通道`
pub fn channel_close(ch_id: i64) -> bool {
    let mut closed = false;
    if let Ok(mut guard) = channels_table().lock() {
        if let Some(entry) = guard.get_mut(&ch_id) {
            entry.sender = None;
            closed = true;
        }
    }
    if closed {
        notify_channel_event();
    }
    closed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_channel_recv_timeout_and_select_multiplexing() {
        // 1. 限时接收：空通道触发超时，并发延迟发送在超时前命中
        let ch1 = channel_new(4);
        assert!(matches!(channel_recv_timeout(ch1, 20), LingVal::Null));

        let ch_delay = channel_new(4);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(25));
            channel_send(ch_delay, LingVal::str("准时到达"));
        });
        let got = channel_recv_timeout(ch_delay, 500);
        assert_eq!(got.to_display_string(), "准时到达");
        channel_close(ch1);
        channel_close(ch_delay);

        // 2. 选择通道：多通道并发即时唤醒（通道 1 先到，无需等待通道 0）
        let c0 = channel_new(4);
        let c1 = channel_new(4);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            channel_send(c1, LingVal::Int(777));
        });
        let res = channel_select(&[c0, c1], 500);
        let LingVal::Map(ref m) = res else {
            panic!("select should return map");
        };
        assert_eq!(m.get("就绪").map(|v| v.to_display_string()).as_deref(), Some("真"));
        assert_eq!(m.get("索引").map(|v| v.to_display_string()).as_deref(), Some("1"));
        assert_eq!(m.get("值").map(|v| v.to_display_string()).as_deref(), Some("777"));
        assert_eq!(m.get("状态").map(|v| v.to_display_string()).as_deref(), Some("命中"));

        // 3. 非阻塞 select（timeout == 0）与定时超时（timeout > 0）
        let res_nb = channel_select(&[c0, c1], 0);
        let LingVal::Map(ref m_nb) = res_nb else { panic!("map") };
        assert_eq!(m_nb.get("状态").map(|v| v.to_display_string()).as_deref(), Some("超时"));
        assert_eq!(m_nb.get("索引").map(|v| v.to_display_string()).as_deref(), Some("-1"));

        // 4. 全部通道关闭时 select 立即退出并返回“已关闭”
        channel_close(c0);
        channel_close(c1);
        let res_closed = channel_select(&[c0, c1], -1);
        let LingVal::Map(ref m_cl) = res_closed else { panic!("map") };
        assert_eq!(m_cl.get("状态").map(|v| v.to_display_string()).as_deref(), Some("已关闭"));
        assert_eq!(m_cl.get("就绪").map(|v| v.to_display_string()).as_deref(), Some("假"));
    }
}
