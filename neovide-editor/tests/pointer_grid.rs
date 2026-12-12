//! A click, or a wheel step, over a floating window reaches that float, and a drag selects to the cell under the
//! pointer: the pane's pointer RPCs let nvim find the window under the screen cell, floats included.
//!
//! The layout is the shape of a sidebar file explorer such as Snacks': a split on the left, with a float laid over
//! it relative to that split (a list starting a few rows down), and a file window on the right. A pointer RPC on
//! grid 1 makes nvim walk only the split layout, so a click on the list lands in the split under it, and the wheel
//! scrolls that split instead of the list; a drag inside the file window, which does not start at screen column 0,
//! ends as many columns right of the pointer as the window is from the screen's left edge. nvim finds floats from
//! grid 0 only from 0.12 on; on 0.11 this test fails either way, so it needs an nvim >= 0.12 on `PATH`.
//!
//! Ignored unless asked for, because it spawns a real nvim and connects to a display for the clipboard (its own
//! `Xvfb`, started in a re-executed child, as `multi_nvim` does). Run with:
//!
//!     cargo test -p neovide-editor --test pointer_grid -- --ignored
use std::time::{Duration, Instant};

use neovide::{live_harness::LiveHarness, live_harness::LiveHarnessOptions, units::GridSize};

#[path = "../../shell/tests/support/own_x_server.rs"]
mod own_x_server;

const CASE_ENV: &str = "POINTER_GRID_CASE";

/// Builds the layout and answers the screen cell of the list's first row as `{row, col}` (0-based), the file
/// window's first screen column (`file_col`, 0-based) and the window ids. The list float starts three rows into the
/// split, as an explorer's list sits below its input.
const SETUP: &str = r#"
vim.o.mouse = 'a'
local file = vim.api.nvim_get_current_win()
local lines = {}
for i = 1, 60 do lines[i] = string.format('file line %02d ', i) .. string.rep('abcdefghij', 4) end
vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
vim.cmd('topleft 30vnew')
local box = vim.api.nvim_get_current_win()
local entries = {}
for i = 1, 50 do entries[i] = 'entry ' .. i end
local list_buf = vim.api.nvim_create_buf(false, true)
vim.api.nvim_buf_set_lines(list_buf, 0, -1, false, entries)
local list = vim.api.nvim_open_win(list_buf, false, {
  relative = 'win', win = box, row = 3, col = 0, width = 30, height = 15, zindex = 50,
})
vim.api.nvim_set_current_win(file)
-- A grid-0 cell is resolved against the positions nvim last drew; draw this layout before anything clicks on it.
vim.cmd('redraw')
local pos = vim.fn.win_screenpos(list)
return { row = pos[1] - 1, col = pos[2] - 1, file_col = vim.fn.win_screenpos(file)[2] - 1, file = file, box = box,
  list = list }
"#;

/// The current window, the list's cursor line and the list's top line.
const STATE: &str = r#"
local list = ...
return { vim.api.nvim_get_current_win(), vim.api.nvim_win_get_cursor(list)[1], vim.fn.getwininfo(list)[1].topline }
"#;

struct Nvim {
    harness: LiveHarness,
    runtime: tokio::runtime::Runtime,
}

impl Nvim {
    fn lua(&self, code: &str, args: Vec<rmpv::Value>) -> rmpv::Value {
        let nvim = self
            .harness
            .neovim_handler()
            .clone_current_neovim()
            .expect("nvim connection");
        self.runtime
            .block_on(async { tokio::time::timeout(Duration::from_secs(30), nvim.exec_lua(code, args)).await })
            .expect("exec_lua timed out")
            .expect("exec_lua failed")
    }

    fn state(&self, list: i64) -> (i64, i64, i64) {
        let answer = self.lua(STATE, vec![list.into()]);
        let v: Vec<i64> = answer.as_array().unwrap().iter().map(|n| n.as_i64().unwrap()).collect();
        (v[0], v[1], v[2])
    }

    /// Polls until `want` holds of the state, or 10 s pass; answers the last state seen.
    fn wait_for(&mut self, list: i64, want: impl Fn((i64, i64, i64)) -> bool) -> (i64, i64, i64) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.harness.pump(Duration::from_millis(10));
            let state = self.state(list);
            if want(state) || Instant::now() >= deadline {
                return state;
            }
        }
    }
}

fn field(map: &rmpv::Value, key: &str) -> i64 {
    map.as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .and_then(|(_, v)| v.as_i64())
        .unwrap_or_else(|| panic!("setup answered no {key}"))
}

fn scenario() {
    let mut nvim = Nvim {
        harness: LiveHarness::with_options(LiveHarnessOptions {
            grid_size: Some(GridSize::new(100u32, 30u32)),
            // `-n`: no swap file, so the edited scratch buffer leaves nothing behind for recovery
            extra_nvim_args: vec!["--clean".to_string(), "-n".to_string()],
            minimum_nvim_version: Some(neovide_editor::NVIM_FLOOR),
            ..Default::default()
        })
        .expect("LiveHarness::with_options failed -- is `nvim` on $PATH?"),
        runtime: tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    while !nvim.harness.is_ready() {
        assert!(
            Instant::now() < deadline && !nvim.harness.has_neovim_exited(),
            "nvim never became ready"
        );
        nvim.harness.pump(Duration::from_millis(16));
    }
    let version = nvim.lua("return vim.fn.has('nvim-0.12')", vec![]);
    assert_eq!(version.as_i64(), Some(1), "this test needs nvim >= 0.12 on PATH");

    let layout = nvim.lua(SETUP, vec![]);
    let (top, left) = (field(&layout, "row") as u32, field(&layout, "col") as u32);
    let (file, list) = (field(&layout, "file"), field(&layout, "list"));
    let file_col = field(&layout, "file_col") as u32;
    println!("list float at screen row {top}, col {left}; file window {file}, list {list}");
    let mut failures = Vec::new();

    // A click on the list's sixth row, with the file window current: the list takes it, on line 6.
    let cell = (left + 4, top + 5);
    neovide_editor::send_mouse_button(&nvim.harness, "left", true, cell, "");
    neovide_editor::send_mouse_button(&nvim.harness, "left", false, cell, "");
    let state = nvim.wait_for(list, |(win, line, _)| win == list && line == 6);
    println!(
        "click on list row 5 from the file window: current {}, list line {}",
        state.0, state.1
    );
    if (state.0, state.1) != (list, 6) {
        failures.push(format!(
            "click from the file window: want list {list} line 6, got {state:?}"
        ));
    }

    // Again with the list current, on its tenth row: still the list, line 10.
    nvim.lua(
        &format!("vim.api.nvim_set_current_win({list}) vim.cmd('redraw')"),
        vec![],
    );
    let cell = (left + 4, top + 9);
    neovide_editor::send_mouse_button(&nvim.harness, "left", true, cell, "");
    neovide_editor::send_mouse_button(&nvim.harness, "left", false, cell, "");
    let state = nvim.wait_for(list, |(win, line, _)| win == list && line == 10);
    println!(
        "click on list row 9 from the list: current {}, list line {}",
        state.0, state.1
    );
    if (state.0, state.1) != (list, 10) {
        failures.push(format!("click from the list: want list {list} line 10, got {state:?}"));
    }

    // Three wheel steps down over the list scroll the list.
    for _ in 0..3 {
        neovide_editor::send_mouse_scroll(&nvim.harness, "down", (left + 4, top + 2), "");
    }
    let state = nvim.wait_for(list, |(_, _, topline)| topline > 1);
    println!("wheel over the list: list top line {}", state.2);
    if state.2 <= 1 {
        failures.push(format!("wheel over the list: want the list scrolled, got {state:?}"));
    }

    // A drag in the file window, from text cell (3, 8) to (6, 18): Visual mode from line 4, column 9 to line 7,
    // column 19 (1-based; the cell is 0-based).
    nvim.lua(
        &format!("vim.api.nvim_set_current_win({file}) vim.cmd('redraw')"),
        vec![],
    );
    let (from, to) = ((file_col + 8, 3), (file_col + 18, 6));
    neovide_editor::send_mouse_button(&nvim.harness, "left", true, from, "");
    neovide_editor::send_mouse_drag(&nvim.harness, "left", to, "");
    neovide_editor::send_mouse_button(&nvim.harness, "left", false, to, "");
    let want = [4, 9, 7, 19];
    let deadline = Instant::now() + Duration::from_secs(10);
    let selection = loop {
        nvim.harness.pump(Duration::from_millis(10));
        let answer = nvim.lua(
            "return { vim.fn.line('v'), vim.fn.col('v'), vim.fn.line('.'), vim.fn.col('.') }",
            vec![],
        );
        let got: Vec<i64> = answer.as_array().unwrap().iter().map(|n| n.as_i64().unwrap()).collect();
        if got == want || Instant::now() >= deadline {
            break got;
        }
    };
    println!("drag in the file window: selection {selection:?}");
    if selection != want {
        failures.push(format!("drag in the file window: want {want:?}, got {selection:?}"));
    }

    assert!(nvim.harness.shutdown(), "nvim did not end when the harness shut down");
    assert!(failures.is_empty(), "failed: {failures:#?}");
}

fn main() {
    if std::env::var_os(CASE_ENV).is_some() {
        if let Ok(Some(kind)) = neovide_editor::detach_stdin_from_nvim() {
            println!("[stdin] a {kind} on stdin would reach nvim as a buffer; stdin is /dev/null now");
        }
        let _server = own_x_server::isolate("pointer_grid", "640x480x24");
        scenario();
        println!("RESULT pass");
        return;
    }
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == "--ignored" || a == "--include-ignored") {
        println!("pointer_grid: ignored (spawns a real nvim); run with `-- --ignored`");
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .env(CASE_ENV, "1")
        .output()
        .expect("re-exec of the test binary failed");
    let stdout = String::from_utf8_lossy(&out.stdout);
    println!("{stdout}");
    if !stdout.lines().any(|l| l == "RESULT pass") {
        panic!(
            "pointer_grid failed ({})\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
