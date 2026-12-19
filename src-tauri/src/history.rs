use crate::monitor::MonitorRect;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW, IsIconic, IsWindowVisible, IsZoomed, SetWindowPos, GWL_STYLE, HWND_TOP,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, WS_THICKFRAME,
};

#[derive(Debug, Clone)]
pub struct MoveAction {
    pub hwnd: isize,
    pub old_rect: MonitorRect,
    pub new_rect: MonitorRect,
    process_id: Option<u32>,
}

impl MoveAction {
    pub fn new(hwnd: isize, old_rect: MonitorRect, new_rect: MonitorRect) -> Self {
        Self { hwnd, old_rect, new_rect, process_id: None }
    }

    pub fn tracked(hwnd: isize, pid: u32, old_rect: MonitorRect, new_rect: MonitorRect) -> Self {
        Self { hwnd, old_rect, new_rect, process_id: Some(pid) }
    }

    pub fn restore(self) {
        let hwnd = HWND(self.hwnd);
        let mut flags = SWP_NOACTIVATE;
        if let Some(pid) = self.process_id {
            if pid == 0 || crate::window::window_process_id(hwnd) != pid
                || unsafe { !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() }
            {
                return;
            }
            flags |= SWP_NOZORDER | SWP_ASYNCWINDOWPOS;
            if self.old_rect.size() == self.new_rect.size()
                || unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32 & WS_THICKFRAME.0 == 0
            {
                flags |= SWP_NOSIZE;
            }
        }
        let (width, height) = self.old_rect.size();
        unsafe {
            let _ = SetWindowPos(hwnd, HWND_TOP, self.old_rect.left, self.old_rect.top, width, height, flags);
        }
    }
}

struct Entry {
    operation: &'static str,
    actions: Vec<MoveAction>,
}

#[derive(Clone, Default)]
pub struct HistoryState {
    undo_stack: Arc<Mutex<VecDeque<Entry>>>,
    on_change: Arc<OnceLock<Box<dyn Fn() + Send + Sync>>>,
}

impl HistoryState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_change(&self, notify: impl Fn() + Send + Sync + 'static) {
        let _ = self.on_change.set(Box::new(notify));
    }

    pub fn latest(&self) -> Option<(&'static str, usize)> {
        self.undo_stack.lock().unwrap().back().map(|entry| (entry.operation, entry.actions.len()))
    }

    pub fn push(&self, operation: &'static str, actions: Vec<MoveAction>) {
        if actions.is_empty() {
            return;
        }
        let mut stack = self.undo_stack.lock().unwrap();
        stack.push_back(Entry { operation, actions });
        if stack.len() > 50 {
            stack.pop_front();
        }
        tracing::debug!("History pushed: total undo levels = {}", stack.len());
        drop(stack);
        if let Some(notify) = self.on_change.get() {
            notify();
        }
    }

    pub fn pop(&self) -> Option<Vec<MoveAction>> {
        let mut stack = self.undo_stack.lock().unwrap();
        let entry = stack.pop_back()?;
        tracing::debug!("History popped: remaining levels = {}", stack.len());
        drop(stack);
        if let Some(notify) = self.on_change.get() {
            notify();
        }
        Some(entry.actions)
    }
}
