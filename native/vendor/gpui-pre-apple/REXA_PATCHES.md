Based on gpui-pre-apple 0.3.12 from crates.io (Apache 2.0).
The shader build reads the existing sibling gpui-pre sources.
AppleTextSystem::all_font_names uses Core Text family enumeration directly
and retains in-memory families. The old per-face attribute helper is unused
and removed. Revisit this patch when upgrading GPUI.
On macOS a worker starts the first family lookup during platform setup. Further lookups refresh the system catalog.
metal_renderer::prepare_renderer builds the Metal device, shaders and pipelines
on a worker, called first thing in rexa-app's main. The first window's renderer
takes them; if the worker failed, or for later windows, they are built in place.
