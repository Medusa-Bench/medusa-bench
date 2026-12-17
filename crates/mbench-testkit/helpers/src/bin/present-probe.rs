// SPDX-License-Identifier: GPL-3.0-or-later
//! R5-3 frame source (test-only): a process that presents real frames, so
//! PresentMon 2.6.1 writes a `capture.csv` with data rows. Started by the test
//! itself (`mbench_testkit::Presenter`); never the game, never a user app.
//!
//! It creates one small window shown with `SW_SHOWNOACTIVATE` (it takes no
//! focus), a D3D11 device and a flip-model DXGI swap chain for that window,
//! then clears the back buffer and calls `Present(1, 0)` in a loop for
//! `argv[1]` seconds (default 30, capped at 120), prints
//! `presents=<n> not_s_ok=<n>` on stderr and exits 0. Any setup failure exits
//! 2 with a one-line reason on stderr.

use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{D3D11CreateDeviceAndSwapChain, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_DESC, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGISwapChain, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, PeekMessageW, ShowWindow, TranslateMessage, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;

fn fail(what: &str, e: impl std::fmt::Display) -> ! {
    eprintln!("present-probe: {what} failed: {e}");
    std::process::exit(2);
}

fn main() {
    let secs = std::env::args().nth(1).and_then(|s| s.parse::<u64>().ok()).unwrap_or(30).min(120);
    // SAFETY: module handle of this exe.
    let inst = unsafe { GetModuleHandleW(None) }.unwrap_or_else(|e| fail("GetModuleHandleW", e));
    // The system `STATIC` class needs no registration (RegisterClassW would
    // need the Gdi feature, outside the R5-3 feature list).
    let class = w!("STATIC");
    // SAFETY: a top-level window of a system class.
    let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("mbench present-probe"), WS_OVERLAPPEDWINDOW, 0, 0, WIDTH as i32, HEIGHT as i32, None, None, Some(inst.into()), None) }
        .unwrap_or_else(|e| fail("CreateWindowExW", e));
    // SAFETY: our own window; SW_SHOWNOACTIVATE never takes focus.
    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };

    let desc = DXGI_SWAP_CHAIN_DESC {
        BufferDesc: DXGI_MODE_DESC { Width: WIDTH, Height: HEIGHT, Format: DXGI_FORMAT_B8G8R8A8_UNORM, ..Default::default() },
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        OutputWindow: hwnd,
        Windowed: true.into(),
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        Flags: 0,
    };
    let mut swap: Option<IDXGISwapChain> = None;
    let mut device: Option<ID3D11Device> = None;
    let mut ctx: Option<ID3D11DeviceContext> = None;
    // SAFETY: every out pointer is a local Option; the description is valid.
    unsafe { D3D11CreateDeviceAndSwapChain(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_FLAG(0), None, D3D11_SDK_VERSION, Some(&desc), Some(&mut swap), Some(&mut device), None, Some(&mut ctx)) }
        .unwrap_or_else(|e| fail("D3D11CreateDeviceAndSwapChain", e));
    let (Some(swap), Some(device), Some(ctx)) = (swap, device, ctx) else { fail("D3D11CreateDeviceAndSwapChain", "no objects returned") };
    // SAFETY: buffer 0 of a flip-model chain (D3D11 tracks the rotation).
    let back: ID3D11Texture2D = unsafe { swap.GetBuffer(0) }.unwrap_or_else(|e| fail("GetBuffer", e));
    let mut rtv: Option<ID3D11RenderTargetView> = None;
    // SAFETY: a render-target view of the back buffer.
    unsafe { device.CreateRenderTargetView(&back, None, Some(&mut rtv)) }.unwrap_or_else(|e| fail("CreateRenderTargetView", e));
    let rtv = rtv.unwrap_or_else(|| fail("CreateRenderTargetView", "no view"));

    let end = Instant::now() + Duration::from_secs(secs);
    let mut i: u32 = 0;
    let mut not_s_ok: u32 = 0;
    while Instant::now() < end {
        let mut msg = MSG::default();
        // SAFETY: message pump of this thread.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: a message just removed from our queue.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        i = i.wrapping_add(1);
        let g = (i % 256) as f32 / 255.0;
        // SAFETY: the view and context belong to the same device.
        unsafe {
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.ClearRenderTargetView(&rtv, &[0.1, g, 0.3, 1.0]);
        }
        // SAFETY: a plain vsync'd present.
        let hr = unsafe { swap.Present(1, DXGI_PRESENT(0)) };
        if hr.is_err() {
            fail("Present", hr.message());
        }
        if hr.0 != 0 {
            not_s_ok += 1;
        }
    }
    eprintln!("present-probe: presents={i} not_s_ok={not_s_ok}");
    drop(rtv);
    drop(back);
    // SAFETY: our own window.
    let _ = unsafe { DestroyWindow(hwnd) };
}
