# Shaders

Precompiled `.cso` are committed so the runtime needs no D3D compiler.
Editing a `.hlsl` without regenerating its `.cso` is a silent bug. Regenerate
with the exact commands below — `src/shader_freshness.rs` re-runs them on
Windows CI and byte-compares the output, so any other flags will fail the
freshness test.

Run from this directory:

```
fxc /nologo /T vs_5_0 /E main        /Fo fullscreen_vs.cso   fullscreen_vs.hlsl
fxc /nologo /T ps_5_0 /E main        /Fo tonemap_ps.cso      tonemap_ps.hlsl
fxc /nologo /T ps_5_0 /E main        /Fo canvas_ps.cso       canvas_ps.hlsl
fxc /nologo /T ps_5_0 /E main        /Fo comp_ps.cso         comp_ps.hlsl
fxc /nologo /T vs_5_0 /E vs          /Fo mask_vs.cso         mask.hlsl
fxc /nologo /T ps_5_0 /E ps          /Fo mask_ps.cso         mask.hlsl
fxc /nologo /T ps_5_0 /E blur_ps     /Fo blur_ps.cso         effects.hlsl
fxc /nologo /T ps_5_0 /E mosaic_down_ps /Fo mosaic_down_ps.cso effects.hlsl
fxc /nologo /T ps_5_0 /E mosaic_up_ps   /Fo mosaic_up_ps.cso   effects.hlsl
fxc /nologo /T ps_5_0 /E ps          /Fo blit_mask_ps.cso    blit_mask_ps.hlsl
fxc /nologo /T vs_5_0 /E vs          /Fo egui_vs.cso         egui.hlsl
fxc /nologo /T ps_5_0 /E ps          /Fo egui_ps.cso         egui.hlsl
```

Entry points and profiles were derived from the shader sources (git history
records no fxc flags). `mask.hlsl`, `effects.hlsl`, `egui.hlsl` and
`blit_mask_ps.hlsl` each hold a shared `vs`/`ps` pair; the other `.hlsl` files
each expose one `main`. There are no `#include` directives.
