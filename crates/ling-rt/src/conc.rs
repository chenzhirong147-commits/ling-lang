use crate::{
    clone_runtime_snapshot, init_runtime_from_snapshot, invoke_closure_val, LingVal,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

static NEXT_ID: AtomicI64 = AtomicI64::new(1);

static TASKS: OnceLock<Mutex<HashMap<i64, JoinHandle<Result<LingVal, String>>>>> = OnceLock::new();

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

/// 向通道发送任意 LingVal 值（克隆后安全跨线程传递）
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
        Some(tx) => tx.send(val),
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
            if let Ok(mut guard) = channels_table().lock() {
                if guard.get(&ch_id).is_some_and(|e| e.sender.is_none()) {
                    guard.remove(&ch_id);
                }
            }
            LingVal::Null
        }
    }
}

/// 非阻塞尝试从通道接收消息（空或关闭时立即返回 LingVal::Null；已断开时回收通道表条目）
pub fn channel_try_recv(ch_id: i64) -> LingVal {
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
    match rx.try_recv() {
        Ok(v) => v,
        Err(TryRecvError::Empty) => LingVal::Null,
        Err(TryRecvError::Disconnected) => {
            drop(rx);
            if let Ok(mut guard) = channels_table().lock() {
                if guard.get(&ch_id).is_some_and(|e| e.sender.is_none()) {
                    guard.remove(&ch_id);
                }
            }
            LingVal::Null
        }
    }
}

/// 关闭通道发送端，使接收循环在消费完缓冲消息后自然退出
pub fn channel_close(ch_id: i64) -> bool {
    if let Ok(mut guard) = channels_table().lock() {
        if let Some(entry) = guard.get_mut(&ch_id) {
            entry.sender = None;
            return true;
        }
    }
    false
}
