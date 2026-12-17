# Overlay under flip-model, OptiScaler and exclusive fullscreen

Status: design note (2026-12-14). Nothing here is built.

## What the strip is
A separate layered window (`WS_EX_LAYERED | TRANSPARENT | TOPMOST | TOOLWINDOW | NOACTIVATE`,
unowned popup, shown with `SW_SHOWNOACTIVATE`, `MA_NOACTIVATE`, `HTTRANSPARENT`). Each tick
`gamewin::Tracker` re-verifies the game window (job object + exact image path, handle still valid,
same pid, not minimised) and `follow::Follow` re-places the strip, re-asserting topmost without
activation on any geometry change and every 4 ticks. A new window handle after a swapchain/window
recreate is picked up by the Tracker's re-enumeration; the strip hides until then.

## Where it works
- Windowed and borderless windowed on a DXGI flip-model swapchain, with or without OptiScaler
  (its Streamline/FG proxies hook Present inside the game process and do not change the top-level
  window). Windows 11 composes the desktop with DWM, so a topmost layered window draws above a
  flip-model borderless window. This is the supported case.
- Windows 10 / DWM-bypass "independent flip" (borderless fullscreen-optimised): DWM may promote the
  game to direct flip and then composites our window through a multiplane overlay or falls back to
  composition. The strip stays visible, at the cost of possibly forcing composition. The A/B rule
  in `overlay.rs` (avg/p99 move under 1 %) is the acceptance test.

## Where it does not
- True exclusive fullscreen (`SetFullscreenState(TRUE)` / legacy FSE): the game owns the display,
  DWM does not composite other windows, so the strip is not visible. Presets use borderless, so
  this does not apply to our flows.
- Windows hardware-protected or overlay-plane-only surfaces: not used by the game.

## If exclusive fullscreen is ever required
Draw in process, as VISE does (core/src/dx12_imgui_overlay.cpp:1088-1098): hook
`IDXGISwapChain::Present`, `Present1`, `ResizeBuffers` and `ResizeBuffers1` via a relaxed vtable
probe; skip frames where Present is called with `DXGI_PRESENT_DO_NOT_WAIT`; and rebuild render
targets (self-heal) whenever the swapchain is recreated. Costs: code injection into the game
(anti-cheat/security review, SECUI-x), a D3D12 draw per frame that perturbs the measurement, and
interaction with OptiScaler's own Present hook ordering. Recommendation: do not build unless a
user needs exclusive fullscreen; keep the external strip.
