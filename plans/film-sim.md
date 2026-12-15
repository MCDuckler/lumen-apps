# Physical film simulation for Photoshopper3000 / Lumen Photos (research, 2026-12-15)

Goal: a second kind of "film look" next to the 295 HaldCLUTs: a simulation of the actual
analog chain (exposure of the film's three colour layers, development with couplers,
grain, halation, printing on paper, scanning). Colour **and** grain come from the stock's
physics and datasheet data, not from a fixed RGB→RGB table.

Status: research only, nothing built.

---

## 1. TL;DR recommendation

1. **Model = spektrafilm** (Andrea Volpato, formerly "agx-emulsion"). It is the reference
   open implementation that darktable 5.8 (module "spektrafilm"), vkdt ("filmsim"), ART,
   a Resolve OFX plugin, FLX Film Lab and a Rust port all build on. Code GPL-3.0, profile
   data CC BY-SA 4.0. Our `p3k-render` is GPL-3.0-or-later, so porting code is allowed.
2. **Port it into `p3k-render` as a new `film` module in Rust**, following the same
   structure vkdt uses on the GPU: every spectral step is turned into a small LUT once per
   (stock, paper, enlarger) setting. Per pixel it is then only LUT lookups and 1D curve
   interpolation, plus a few Gaussian blurs (DIR couplers, halation, scatter) sized in
   **micrometres of film**. On CPU with rayon this should be well inside interactive time at
   preview size. Read `turbasvin/spektrafilm-rs` (GPL-3.0, Rust, wgpu preview, claims
   bit-identical to Python) as a crib or even a dependency.
3. **Grain = film-space tiles, Fotufilm-style** (Apache-2.0): render a patch of virtual
   emulsion once per stock, crystal by crystal, at a set of density levels. Keep each level
   as a summed-area table. Every pixel then averages the light through its own footprint of
   film. This gives correct grain at **any** output resolution (preview and export match), costs
   about as much as today's grain, and is calibrated against the datasheet's RMS granularity.
   Ship vkdt's analytic spot-noise grain as a simpler v1 if needed.
4. **Server:** film sim needs a **scene-linear, wide-gamut base with highlight headroom**.
   The current `/photos/{id}/base` is an 8-bit gamma JPEG in sRGB with clipped highlights. Add a
   16-bit linear Rec.2020 base. For full-res exports and galleries, have the server call the
   Rust renderer (CLI or pyo3) instead of writing a second Python implementation. That fits the
   12-15 decision "server may be retired for Rust later" and removes parity work.

---

## 2. What exists (survey)

| Project | Model | Grain | Halation | Speed / platform | Licence |
|---|---|---|---|---|---|
| **spektrafilm** (Python) | Full spectral chain: RGB→spectrum (hanatos2025 upsampling) → 3-layer film exposure → density curves → DIR + masking couplers → grain → enlarger (Y/M dichroic filtration, preflash) → paper curves → scan/view illuminant → CIE XYZ → output | Stochastic Poisson-binomial particle model per layer, 3 sub-layers (fast/mid/slow), dye-cloud blur, micro-structure clumping | Gaussian scatter core + exponential tail, back-reflection halation as N bounces (σ·√k) | "~10 s for 6 MP", full-res export very slow | GPL-3 code, CC BY-SA 4.0 profiles/LUTs |
| **darktable 5.8 spektrafilm module** | Same as above; data packs downloaded and checksummed; frame long edge (mm) sets the physical scale | as above ("blur, then recovery") | as above + camera "diffusion" filters (Pro-Mist, Glimmerglass, CineBloom) | darktable pixelpipe | GPL-3 |
| **vkdt filmsim** | Port of spektrafilm on Vulkan/GLSL; per-stock data baked into `filmsim.lut` (rows: log sensitivity, dye density, parametric density curves) | **Analytic:** per-sublayer binomial variance `p(1-p·u)` × hashed "spot noise" on a µm-scaled lattice (no per-pixel RNG, stable when zooming) | parametric (radius, bounces, decay) | real-time | BSD-2 + GPL-3 parts, data CC BY-SA |
| **spektrafilm-rs** (Rust) | Full port: f32 wgpu preview (claims 60 fps at 6 MP), f64 CPU export bit-identical to Python; 30+ profiles; `rawler` RAW decode | bit-exact MT19937 port of the Python grain | yes | fast | GPL-3.0 |
| **Fotufilm** (Swift + Halide, Metal/WebGPU/CPU, Linux build) | Spectral 81-λ (380–780 nm / 5 nm), D-log H curves, print/scan, 47 film profiles + 9 print/scan media | **Physical micro-emulsion tiles** (see §4.3) | physical, coupled to format | 1080p ~20 ms Metal; 24 MP +0.8–2.5 s CPU | Apache-2.0 code, CC BY-SA 4.0 profiles |
| **spectral_film_lut** (Jan Lohse) | Datasheet spectral pipeline, but **exports LUTs** (negative and print separately) | Overlay that depends only on frame size, not on the stock | pre-negative node | Python, offline | MIT |
| **Filmulator** | Not colour: simulates **developer diffusion and exhaustion** (local tone mapping), Film Area = blur radius, Drama = reservoir exchange | – | – | C++ | GPL |
| **"Emulating Emulsion"** (Jang/Karaimer/Brown, SIGGRAPH 2025 poster) | Compact fitted model: 3×3 matrix → per-channel 4-param sigmoid in log-exposure → 3×3; 30 params, fitted to one Velvia roll | out of scope | out of scope | trivial | no code |
| Dehancer (commercial) | Profiles from **real film** printed on paper and measured with a spectrophotometer, 3 exposures per stock (push/pull) | "rebuilds the image from granules" | 8 profiles | GPU plugin | proprietary |
| FilmConvert / Resolve Film Look Creator | marketing only; FLC has no stock names, built from parameters (halation, bloom, grain, gate weave) | – | – | – | proprietary |

Takeaway: everyone who is serious uses **datasheet spectral data + characteristic curves +
coupler model + a print stage**. The print stage matters: negative film was designed to be
printed, and most "film LUTs" (including our RawTherapee pack) emulate a scanner instead.

---

## 3. How the colour model works (from spektrafilm source)

Stages in order, with the math where the code states it. File references are to
`spektrafilm/src/spektrafilm/…`.

### 3.1 Input
Scene-linear RGB in a named colour space (Rec.2020 or ProPhoto recommended), optionally with
auto-exposure. The pipeline crops and rescales to the **film format** (e.g. 36 mm long edge),
which defines `pixel_size_um`. Every spatial effect is specified in µm and converted with it.

### 3.2 Camera → film layer exposure (`stages/filming.py`, `utils/spectral_upsampling.py`)
- `rgb → XYZ` (CAT16 to the stock's reference illuminant, e.g. D55); `b = X+Y+Z`, chromaticity
  `xy = XYZ.xy / b`.
- Upsample to a smooth spectrum (**hanatos2025**: coefficient LUT over chromaticity, file
  `data/luts/spectral_upsampling/hanatos_irradiance_xy_coeffs_250304.lut`). Because exposure is
  linear in the spectrum, `raw_layer = b · ∫ S(λ; xy) · sens_layer(λ) dλ`. **The whole step
  is a 2-D LUT over chromaticity (triangular coords) × the scalar b.** It is precomputed per stock
  (`get_filming_tc_lut`) and read with bicubic interpolation. Optional UV/IR band-pass filters
  multiply into the sensitivities.
- `raw *= 2^EV`, then highlight boost, then camera-side diffusion filter, lens blur and
  halation/scatter in linear exposure space, then `log_raw = log10(raw)`.

### 3.3 Development (`model/develop.py`, `couplers.py`, `density_curves.py`)
- `density_cmy = interp(log_raw, log_exposure / gamma_factor, density_curves)` per channel
  (256-sample curves from the datasheet; `gamma_factor` = push/pull contrast).
- **DIR couplers:** 3×3 matrix `M = diag(γ_same·k_same) + offdiag(γ_inter·k_inter)`; row =
  donor layer, column = receiver. Defaults: same-layer γ = (0.341, 0.324, 0.273); interlayer
  R→GB (0.355, 0.305), G→RB (0.154, 0.358), B→RG (0.171, 0.225).
  `correction = density_silver · M`, spatially blurred (Gaussian σ = 20 µm, plus 6 % exponential
  tail of 200 µm); `log_raw' = log_raw − correction`; re-interpolate through
  **pre-coupler curves** (computed once by inverting the effect on a grey ramp, so a grey
  ramp still reproduces the datasheet). The result: colour separation and saturation, plus
  local contrast (an edge effect).
- **Masking couplers:** a negative contribution in the dye absorption spectra (that's the
  orange mask). Lives in the profile's `channel_density`.

### 3.4 Print (`stages/printing.py`)
- `density_spectral(λ) = density_cmy · channel_density(λ)ᵀ + base_density(λ)` (81 λ).
- `light(λ) = enlarger_illuminant(λ) · filters_YM(λ) · 10^(−density_spectral)`.
- `print_raw = ∫ light · paper_sens dλ`, normalised so a mid-grey (0.184) negative prints at
  geometric mean 1; `× print_exposure`; + preflash; optional enlarger diffusion.
  **Precomputable as a 3-D LUT over (C, M, Y) film density** (`spectral_compute_enlarger`,
  `lut_resolution = 17`).
- `print_density = interp(log10(print_raw), paper curves)` (with optional curve "morph").

### 3.5 Scan / view (`stages/scanning.py`)
- `XYZ = ∫ viewing_illuminant · 10^(−print_density_spectral) · CMF / norm`, again a **3-D LUT over
  print CMY**. Then viewing glare (3 %), XYZ → output RGB, then gamut compression in OkLCh/CAM16
  (soft roll-off, no hard clip), scanner blur + unsharp mask, OETF.
- Alternative path: scan the negative directly (skip the print stage). That is what a lab scan
  of a negative gives.

### 3.6 Profile data format (`data/profiles/*.json`, 28 stocks)
Per stock: `wavelengths[81]`, `log_sensitivity[81×3]`, `channel_density[81×3]` (dye
absorption), `base_density[81]`, `midscale_neutral_density[81]`, `log_exposure[256]`,
`density_curves[256×3]`, `density_curves_layers[256×3×3]` (sub-layers for grain), a parametric
`density_curves_model` (sum of CDFs: centers/amplitudes/sigmas 3×3), plus `info` (type
negative/positive, reference + viewing illuminant, `target_print`, densitometer Status M).

Stocks shipped: Portra 160/400/800 (+push1/2), Ektar 100, Gold 200, UltraMax 400, Vision3
50D/250D/200T/500T, Verita 200D, Ektachrome 100, Kodachrome 64, Fuji C200, Pro 400H,
Superia X-TRA 400, Provia 100F, Velvia 100. Papers and print films: Portra/Supra/Ultra/Premier
Endura, Ektacolor Edge, Crystal Archive Type II, Kodak 2383/2393. Fotufilm adds about 20 more
stocks, including B&W (Tri-X, HP5+). The author notes that Fuji datasheets are less self-consistent than
Kodak's, and that dye densities are "generic because they are usually not published".

---

## 4. Grain: what exists and what to use

### 4.1 Physics that any model must respect
- Grain lives in the **negative's density**, per dye layer, before printing. The print's
  contrast then reshapes it. That's why grain looks different in shadows and highlights, and
  why it grows when you under-expose and then print up.
- **Granularity is a property of film area, not of pixels.** Kodak's "diffuse RMS granularity"
  is 1000 × σ(D) measured with a **48 µm aperture** at D = 1.0. Smaller apertures read more
  variance (σ·√area ≈ const, Selwyn). A correct renderer therefore gives each pixel the
  σ that its own **footprint in µm** would read. Preview (~18 µm/px for 36 mm at 2048 px) and
  export (~6 µm/px at 6000 px) then look the same at the same viewing size.
  **Our current grain is defined in output pixels** (`grain_size` = cell px, white noise,
  nearest-upscaled blocks, midtone parabola mask), so preview and export differ, and it doesn't
  depend on the stock.
- Colour negatives have 3 layers × 2–3 sub-layers (fast/mid/slow); fast layers have bigger
  crystals, so more noise. The blue-sensitive (yellow-dye) layer is usually coarsest
  (spektrafilm default particle scale R,G,B = 1.6, 1.6, 3.2). Dye clouds are ~1–3 µm and
  merge. Records are roughly independent, which gives colour grain.

### 4.2 Algorithms ranked

| Approach | Quality | Cost | Notes |
|---|---|---|---|
| Newson et al. Boolean model + Monte Carlo filter (IPOL 2017, CGF 2017) | Physically exact, resolution-free | **2.4 s for one 512² grey image** (pixel-wise, parallel) | Reference only. `λ(y) = 1/E[πr²] · log(1/(1−ũ(y)))`, grain radii log-normal, output = Gaussian-filtered Boolean indicator via N Monte Carlo offsets. Code GPL-3. |
| Zhang/Wang/Tian/Pappas 2023 (TOG, "Film Grain Rendering and Parameter Estimation") | Analytic 2nd-order statistics of the filtered Boolean model → correlated signal-dependent noise; 10⁶× faster than Newson | real-time | ⚠ **Patented: US 12,705,810 B2, granted 2026-08-11, Northwestern University.** Claim 1: model grains, identify constant-value regions, derive 2nd-order stats from them, synthesize grain as correlated signal-dependent noise. Don't copy this method. |
| spektrafilm Poisson-binomial particles per pixel | good statistics, per-layer, sub-layers | one RNG draw per pixel per layer per sub-layer | Particle count = pixel area / particle area, so it is resolution-aware; texture is only per-pixel + blur |
| vkdt analytic spot noise | good, smooth, zoom-stable | very cheap (GPU fragment) | variance from binomial `p(1−p·u)` per sub-layer, shape from hashed Gaussian particles on a µm lattice, 4×4 cells × up to 12 particles |
| **Fotufilm film tiles** | best: physically laid crystals, Jarvis dye-cloud kernel `exp(−r/1.45 µm)`, calibrated to datasheet σ48 (0.86–1.21 of the sheet across 7 stocks) | one-off tile build 0.8 s CPU per stock, then ~4 SAT lookups per pixel per level pair | 256 µm seamless tile at 1 µm texels × 17 density levels per record; frame laid in 128 µm blocks with hashed offset + 8 flips, 16 µm cross-fade, read twice (2nd grid offset half a block, sum/√2) against repetition; blend neighbouring levels with variance-preserving renormalisation |
| Neural Film Grain Rendering (Lesné/Gousseau/Ladjal/Newson, CGF 2025) | learned from the Boolean model | fast on GPU | needs ML inference; not worth it here |
| AV1 film grain synthesis (AR model + piecewise scaling) | codec-oriented, plausible | trivial | not physical, ties to pixel lattice |

**Recommendation:** implement **Fotufilm-style tiles** in `p3k-render` (Apache-2.0, can be ported
freely; credit it). Bake tiles per stock at first use and cache them on disk under
`~/.cache/lumen-photos/film/<stock>-<hash>`. Inputs per pixel: developed CMY density and
footprint (µm). Grain is added to negative density, **before** the enlarger, so the paper
contrast acts on it. Controls: Amount, Size (magnifies the film, divides σ), Colour (records
independent ↔ shared), Scan softness (footprint). Moving these sliders rebuilds nothing.
Fallback/v1: vkdt's analytic spot noise (cheap, no cache).

---

## 5. Halation, scatter, diffusion

- spektrafilm defaults: in-emulsion scatter core σ = (2.2, 2.0, 1.6) µm + exponential tail
  (9.3, 9.7, 9.1) µm with weights (0.78, 0.65, 0.67); back-reflection halation strength
  R/G/B = (5 %, 1.5 %, 0 %), first σ = 65 µm, 3 bounces, decay 0.5, σₖ ∝ √k, renormalised
  (energy-preserving).
- Applied **on linear exposure before the log**, so it needs real highlight energy. With a
  clipped 8-bit base the effect is weak; spektrafilm's "highlight boost" (boost EV over a
  range, protect above protect_ev) reconstructs pre-clip irradiance as a stopgap.
- Our existing halation/bloom (server `apply_halation` / `apply_bloom`, sRGB-encoded,
  output px) stays for the LUT path. In film mode they are replaced by the physical versions.

---

## 6. Integration with Photoshopper3000

### 6.1 Input base (server work, required)
- New endpoint `GET /api/photos/{id}/base_linear`: rawpy `postprocess(gamma=(1,1),
  no_auto_bright=True, output_bps=16, output_color=ColorSpace.ProPhoto or a Rec.2020 matrix,
  highlight_mode=Blend/Reconstruct, use_camera_wb=True)` + lens correction. Same long edge as
  `/base`. Format: 16-bit PNG, or half-float (EXR/raw f16 + small header). Cached like
  `/base`. Non-RAW sources: decode sRGB → linear (no headroom).
- Keep white balance in the pre-film linear stage (camera WB ≠ film filtration; film has its
  own reference illuminant, D55 for daylight stocks, 3200 K for tungsten stocks like Vision3 500T).

### 6.2 Recipe
New optional block, a no-op when absent so old edits render the same:
```json
"film": {
  "stock": "kodak_portra_400", "paper": "kodak_portra_endura", "exposure_ev": 0, "push_pull": 0,
  "print_exposure": 1.0, "filter_y": 0, "filter_m": 0,
  "couplers": 1.0, "halation": 1.0, "scatter": 1.0,
  "grain": 1.0, "grain_size": 1.0, "grain_colour": 1.0, "scan_softness": 1.0,
  "format": "135" | "120_645" | "120_67" | "4x5" | "half_frame",
  "seed": 0
}
```
`film` and `lut` are mutually exclusive in the UI. `PIPELINE_VERSION` bump not needed
(new field only). `recipe_hash` covers it automatically.

### 6.3 Pipeline placement
Film sim replaces the colour core, so the order becomes:
`linear base → WB + exposure (linear) → [film: expose → halation/scatter → develop (+DIR, grain)
→ print → scan] → display-referred sRGB → existing "scan edits" (contrast, curve, HSL, split
tone, matte, vignette, sharpen) → rotation/crop → overlays`.
Light/tone sliders that currently come *before* the LUT (highlights/shadows/contrast/curve/
saturation) then either act on the scanned result (simplest, matches darkroom-then-edit
thinking), or are hidden in film mode. Decide in UI (see §9).

### 6.4 Implementation in `p3k-render`
- `film/profile.rs`: load spektrafilm JSON (serde), ship profiles + `SPEKTRAFILM_LICENSE.txt`
  + CHANGELOG (the licence requires changes to be tracked separately).
- `film/spectral.rs`: hanatos2025 coefficient LUT reader → per-stock 2-D tc LUT
  (≈128² × 3); enlarger and scanner 3-D LUTs (17³–33³, tetrahedral or trilinear). Build on stock/paper/
  filter change only (≈ ms–100 ms, cache by params hash).
- `film/develop.rs`: 1-D curve interp, DIR matrix + pre-coupler curves, separable Gaussian +
  exponential-tail blurs (reuse `blur.rs`), all in µm via `pixel_size_um = format_mm·1000 /
  long_edge_px`.
- `film/grain.rs`: tiles + SAT (above); seed = stable per photo (reuse leak-seed scheme).
- `film/halation.rs`.
- Gamut compression in OkLCh at the end (spektrafilm `compress_rgb`).
- Parity/regression tests: synthetic grey ramp + Macbeth chart vs spektrafilm Python output
  (run `spektrafilm` once offline to make fixtures, like the existing parity fixtures).
  Grain is checked by statistics (σ through a 48 µm aperture vs datasheet), not pixel equality.

Expected cost per preview (2048 px, ~4 MP), CPU rayon, rough estimate: LUT/curve passes
~10–20 ms, three to four separable blurs ~20–40 ms, grain ~20–40 ms. Interactive, and
in the same range as today's halation + bloom. A wgpu path is optional (spektrafilm-rs shows
it works).

### 6.5 Server / export
Avoid a second implementation. Options:
- **(recommended)** `p3k-render` CLI binary (`p3k-render film --in base_linear.png --recipe r.json
  --out x.jpg`) called by `render_worker.py` when `recipe.film` is set. Full-res exports
  decode the RAW at full size to linear 16-bit first (existing `decode_full_*` with gamma 1).
- pyo3 module (`import p3k_render`), more work, faster, no temp files.
- Use the Python `spektrafilm` package directly on the server (GPL, `pip install`): zero port
  work for exports, but slow (~10 s per 6 MP, minutes at 24 MP) and the native preview would
  still need the Rust port, so two implementations to keep in sync.

Thumbnails, galleries and the slideshow then just work through the existing render cache.

### 6.6 UI (Looks tab, native)
- Picker: "LUTs" | "Film" segments. Film list grouped Colour negative / Slide / Cinema /
  (later) B&W, with live thumbnails of the current photo (cheap: preview at 256 px).
- Paper picker defaults to the stock's `target_print`; "Scan negative" toggle.
- Sliders: Film exposure, Print exposure, Y/M filtration (darkroom colour head), Push/Pull,
  Couplers (saturation), Halation, Grain amount/size/colour, Format.
- Auto print balance: neutral grey prints neutral (spektrafilm already normalises to
  0.184 grey), so a fresh pick looks right without fiddling.

---

## 7. Licences and risk

- spektrafilm code GPL-3 (its README extends "derivative" to tools "directly inspired by its
  methods"): fine, `p3k-render` and lumen-apps are GPL-3.0-or-later.
- Profiles and LUTs derived from them: **CC BY-SA 4.0** → ship `SPEKTRAFILM_LICENSE.txt`, credit
  in About/NOTICE.md, keep share-alike for any modified profiles, don't modify the licence file.
  Same terms as the RawTherapee LUT pack already in `server/luts/`.
- Fotufilm: Apache-2.0 code (NOTICE + credit), CC BY-SA 4.0 profiles.
- vkdt: BSD-2 + GPL-3 parts.
- Newson IPOL code GPL-3.
- **Patent US 12,705,810 B2** (Northwestern; filed 2024-03-18, granted 2026-08-11): covers grain
  synthesised as correlated signal-dependent noise from second-order statistics derived from a
  grain model on constant image regions. The tile approach (explicit crystals, sampled film) and
  spektrafilm's particle sampling are different techniques. Avoid copying the Zhang 2023
  analytic method. Not legal advice. P3K is a personal tool, but galleries are public.

---

## 8. Phases

- **F0** – Spike. **DONE 2026-12-15.** `render/tools/film_ref.py` (venv `~/.cache/p3k-film-ref/venv`,
  Python 3.13 via standalone uv at `~/.local/opt/uv/uv`, spektrafilm pinned 3bb2c2d, core deps only,
  no Qt GUI). 6 ARWs × 5 negatives (Portra 400, Gold 200, Ektar 100 → Portra Endura; C200 → Crystal
  Archive II; Vision3 250D → 2383) + RawTherapee LUT on the exposure-matched 8-bit base for comparison.
  Output + sheets: `~/.cache/p3k-film-ref/out/*__sheet.jpg`. Results:
  - Python: ~10–13 s per 2048 px render; needs `use_enlarger_lut`/`use_scanner_lut` (+ fast stats),
    otherwise the per-pixel 81-band arrays OOM at 6 GB.
  - Look: clearly better than the LUTs. Highlights on skin, white shirts and stage lights roll off
    instead of clipping (the linear-base argument confirmed), stocks distinct, fine grain present.
  - Backlit/sunset frames print dark with crushed shadows: the UI needs Print exposure and the
    auto print balance should meter the subject, not the frame average.
  - Slide stocks have no paper in the data → leave them out (print look only) or add later.
- **F1** – Server `base_linear` endpoint. **DONE 2026-12-15 (uncommitted, live server not
  restarted).** `photo-edit/server`: `GET /api/photos/{id}/base_linear` → 16-bit RGB PNG, linear
  ProPhoto (gAMA 1.0), same size as `/base` (half-size rawpy decode, camera WB, no auto-bright,
  lens correction, Lanczos to 2048). Cache `previews_linear/`, LRU-trimmed to
  `linear_base_cache_mb` (2 GB). ~2 s cold, 16 MB per photo. Full-res linear decode for export
  still to do (F6).
- **F2** – `p3k-render::film` colour core. **DONE 2026-12-15 (uncommitted).**
  - `render/tools/film_bake.py` → `render/data/film/` (8 MB, CC BY-SA, embedded with
    `include_bytes!`): 16 negatives + 8 papers; per film a 192² tc LUT (spectral upsampling ×
    sensitivity, window adaptation, input gamut compression), curves, spectra (NaN wavelengths →
    mask, as `density_to_light` zeroes them), digested coupler/halation/grain defaults, white
    raw for the print balance; per paper the model-evaluated curves, linear sensitivity, viewing
    illuminant and XYZ→sRGB (CAT02); common: illuminants, dichroic filters, CMFs, CAM16-UCS
    C_max table + test vectors; neutral print filters per paper × film.
  - `render/src/film/`: `Negative` (tc LUT Mitchell lookup × b, EV, develop with DIR couplers
    via the pre-inhibition curves), `Print` (enlarger with CC filters + mid-grey balance + print
    exposure, paper develop, scan, CAM16-UCS output gamut compression, sRGB), `auto_exposure_ev`
    (centre-weighted), `simulate`. The print/scan chain depends only on film density, so it is
    baked per settings into an n³ table (33³: 31 ms bake, ≤0.96/255 vs exact; 49³ ≤0.44/255).
  - Parity (`tests/film_parity.rs`, fixtures from `tools/film_fixtures.py`: chart + landscape,
    7 setting combos, spektrafilm with spatial/stochastic off, exact spectra): max 0.017/255.
  - Speed: 2047×1368 frame in ~90 ms incl. table bake (rayon, release).
  - `cargo run --release --example film -- IN.png OUT.jpg FILM PAPER [EV]` renders a
    `base_linear` PNG.
- **F3** – Spatial. **DONE 2026-12-15 (uncommitted).** `render/src/film/spatial.rs`: spektrafilm's
  Gaussian (FIR σ<3 px with symmetric reflect, Young–van Vliet IIR σ≥3 px, vertical pass by
  column chunks), exponential = 3-Gaussian mix, halation (scatter core+tail, 3 back-reflection
  bounces, renormalized), DIR-coupler diffusion (20 µm Gaussian + 6 % 200 µm exponential tail),
  scanner unsharp (0.7 px, 0.7), mean viewing glare (0.03 %) in the print table; µm → px from
  `format_mm` (36) and the long edge. Parity with spatial on: max 0.035/255 (display-clipped;
  spektrafilm encodes unsharp undershoot to negative values). `FilmPipeline` caches stages:
  2.8 MP full ~400 ms, exposure/couplers change ~250 ms, print filters/exposure ~75 ms
  (33³ table while dragging, 49³ settled). Not ported: highlight boost (default 0), lens blur,
  Pro-Mist-style diffusion filters (→ F7).
- **F4** – Grain. **DONE 2026-12-15 (uncommitted)** with spektrafilm's own model instead of
  vkdt/Fotufilm: `render/src/film/grain.rs`, sub-layer particle model (3 sub-layers per dye from
  the stock's layer curves, Poisson seeds, binomial development folded into one exact Poisson
  draw by thinning, dye-cloud blur, 0.65 px blur). Crystal count ∝ pixel area, so grain stays
  consistent between preview and export resolution. RNG hashed from (seed, channel, sub-layer,
  row): stable across re-renders. Knobs `grain` (amount) and `grain_size` (crystal scale).
  Statistics vs spektrafilm (`tools/film_grain_fixture.py` → `grain_stats.json`, 3 stocks ×
  2 pixel sizes × 4 densities): SD within 5 %; means as the reference's or closer to the input
  (the reference's rounded normal approximations bias up to +0.015). Found on the way: the
  reference binomial's inverse CDF underflows near p = 1 and walks all n crystals.
  All stocks share spektrafilm's grain parameters (differences only via the layer curves);
  per-speed defaults (Ektar finer, Portra 800 coarser) would be our own addition → F5 presets.
- **F5** – DONE 2026-12-15. Recipe `film` block (render `recipe.rs` FilmSpec, server `models.py`
  FilmSpec); `film::render_recipe` (exposure → meter offset, WB → input matrix, the rest on the
  print via `print_recipe`); editor fetches `/base_linear` once per photo and keeps a
  `FilmPipeline`; Looks tab "Film Simulation": stock tiles with real film thumbnails, paper chips,
  9 sliders; `l` toggles Looks. A LUT stays in the recipe, paused, while a film is on (Remove
  brings it back; picking a LUT replaces the film). Grain/halation/bloom fields hidden in film mode.
- **F6** – DONE 2026-12-15. `render/src/bin/p3k-film` (stdin: recipe JSON line + linear f32;
  stdout: sRGB f32 as `render_array` returns it). Server `app/film.py`: linear base ≤ 2048 px,
  fresh linear decode above; used by exports (`_render_sync`, batch), edited previews, grid
  thumbs, histogram, publish fallback; failure or missing binary → regular render. Film recipes'
  cache hashes carry `FILM_VERSION`. Not covered: the denoise loupe. 24 MP ≈ 15 s, 1.6 GB.
- **F7** – Extras: B&W stocks (Fotufilm data), push/pull ladders, Filmulator-style developer
  exhaustion as a "Development" control, custom stocks.

---

## 9. Decisions (2026-12-15)

1. **Print look only.** No "scan negative" mode, no process toggle in recipe/UI.
2. Slider placement: Exposure + WB act **before** the film (camera side, linear); all other
   Light/Colour/Effects sliders act **after** on the finished print (editing the scan). LUT and
   old halation/bloom are hidden in film mode (film has its own physical halation).
3. **Own port** in `p3k-render`; spektrafilm-rs only as a reference to read.
4. PWA/iOS **only show server renders** of film edits (no film editing there).

## Sources

- spektrafilm: https://github.com/andreavolpato/spektrafilm (code read: `runtime/pipeline.py`,
  `stages/filming.py`, `printing.py`, `scanning.py`, `model/develop.py`, `couplers.py`,
  `density_curves.py`, `grain.py`, `runtime/params_schema.py`, profile JSON)
- Intro thread: https://discuss.pixls.us/t/spectral-film-simulations-from-scratch/48209
- darktable module: https://docs.darktable.org/usermanual/5.8/en/module-reference/processing-modules/spektrafilm/
- vkdt filmsim: https://github.com/hanatos/vkdt/blob/master/src/pipe/modules/filmsim/readme.md
  (+ `develop.glsl` grain)
- spektrafilm-rs: https://github.com/turbasvin/spektrafilm-rs
- Fotufilm: https://github.com/DhaliwalX/fotufilm-engine (`docs/film-grain.md`),
  https://discuss.pixls.us/t/fotufilm-an-open-source-film-simulation-engine/60539
- spectral_film_lut: https://github.com/JanLohse/spectral_film_lut
- Newson, Faraj, Galerne, Delon, "Realistic Film Grain Rendering", IPOL 7 (2017) 165–183:
  https://www.ipol.im/pub/art/2017/192/ ; Newson, Delon, Galerne, CGF 36(8) 2017:
  https://hal.archives-ouvertes.fr/hal-01358392
- Zhang, Wang, Tian, Pappas, "Film Grain Rendering and Parameter Estimation", ACM TOG 2023,
  DOI 10.1145/3592127: https://history.siggraph.org/?p=132288
- US 12,705,810 B2: https://image-ppubs.uspto.gov/dirsearch-public/print/downloadPdf/12705810
- Neural Film Grain Rendering (CGF 2025): https://diglib.eg.org/handle/10.1111/cgf70076
- Jang, Karaimer, Brown, "Emulating Emulsion" (SIGGRAPH 2025 poster):
  https://musicofmusix.github.io/siggraphposters25
- Filmulator algorithm: https://discuss.pixls.us/t/filmulator-algorithm-in-other-editors/1033/20
- Kodak RMS granularity definition: https://www.manualsdir.com/manuals/159769/kodak-d-32.html?page=12
- Dehancer profiling: https://blog.dehancer.com/articles/how-we-build-film-profiles/
- Resolve Film Look Creator: https://blog.frame.io/2024/08/15/what-is-resolves-new-film-look-creator-plugin/
