gpui: Enable `gpui_platform/experimental-glass` to paint refractive
backgrounds with `.material(liquid_glass())`. Use `.interactive()` on a glass
material with a stable element ID for pointer lighting and spring-driven
press and drag feedback. `glass_container()` joins up to four neighboring
controls' glass backgrounds using their layout and interaction state.
Use `glass_group` for explicit shapes.
On Linux and FreeBSD, wgpu samples earlier content
in the same window. Other backends use a solid fallback. With
the feature enabled, add `Fill::Glass` to exhaustive matches on `Fill`.
