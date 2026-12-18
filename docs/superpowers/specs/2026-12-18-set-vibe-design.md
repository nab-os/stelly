# A set's vibe — design (short)

Date: 2026-12-18 · Branch: `set-live` · Builds on: `2026-12-18-prep-four-steps-design.md` (slice 1)

## Why
A DJ preparing a set wants to say what it should *feel* like — "dark and hypnotic", "warm disco", "rainy Sunday" — not only how much energy it has. Today Build picks by the energy curve, how well tracks mix, and the person's own tracks; the mood is left to chance. Stelly already has what it needs: a CLAP text tower that turns any phrase into a direction (`server/src/text.rs`, `/api/text/embed`), CLAP vectors for tracks in the space, and per-track "describe" scoring against words.

## What (approved by the user)
- **One vibe for the whole set**, set on **Brief** beside the energy curve (not a curve over the night).
- **Vibe field**: suggestion chips (*dark · hypnotic · warm · groovy · euphoric · melancholic · deep*), several can be picked, plus free words ("90s French house"). The chosen words together are the vibe.
- **A lean, not a filter**: at each spot Build prefers candidates closer to the vibe *among those that still fit the energy and mix well*; mixing quality and the energy curve win over vibe.
- **Strength slider**: "a hint" → "strongly" (how much vibe counts against mixing/energy).
- **Never touches the person's tracks**: their tracks are never dropped or moved for being off-vibe.
- **Check**: tracks far from the vibe get a quiet "off-vibe" mark (Stelly's picks only; informational, not a checklist failure); the swap list ranks candidates by vibe as a tiebreak after the mix rating.
- **Changeable any time**: Build says "vibe changed since the last build" (as for the curve) and Rebuild applies it.

## Non-goals / anti-goals
- No mood that changes over the night (possible later, as a second curve).
- No library tagging, no new model.
- Anti-goal: a strong vibe that makes the night badly mixed or breaks the energy curve; a vibe that silently removes the person's tracks; the vibe making "ready" fail.

## Approaches
- **A. Lean in the drafter's choice (chosen).** Store `SetDoc.vibe { words, strength }` (additive). On Build, the server embeds the words once with the text tower (mean of the phrase embeddings, as text steering does), scores every candidate's CLAP vector by similarity relative to the space's baseline (like `describe`), and adds `strength × vibe` to the drafter's candidate ranking after the mix-quality cut (only among candidates that already pass the ok threshold). Cheap, honest, keeps mixing first.
- B. Filter the pool to the N closest tracks before drafting. Simple but can starve mixing (more cuts, more risky) and fights the energy curve. Rejected.
- C. Use only the fixed describe vocabulary as tags. Limits words to a list; no free text. Rejected.

## Shape of the work (for the plan)
- core: `SetDoc.vibe: Option<Vibe { words: Vec<String>, strength: f32 }>` (serde default, skipped when None; strength 0..1, default 0.5); `SetEdit::Vibe { vibe: Option<Vibe> }`; `built_vibe` alongside `built_curve` so Build can say it changed; `SetSummary` unchanged.
- server: drafter takes an optional per-track vibe score (`HashMap<i64, f32>` 0..1) computed in the hub from the text tower + space before drafting; used as a tiebreak/lean in candidate ranking (fresh picks, bridges, ways into kept tracks) scaled by strength; when the text tower isn't available the vibe is ignored and the draft says so (`said`: "vibe not available on this server"). An endpoint or summary field giving each track's vibe closeness for Check's "off-vibe" mark (e.g. `GET /api/sets/{id}/vibe` → `{track: score}` for the set's tracks, or computed alongside the draft and stored per row) — builder's choice, cheapest honest path.
- app: Brief "Vibe" section (chips + free text + strength slider, saves only); Build "vibe changed since the last build"; Check off-vibe mark on Stelly's picks below a threshold; swap list tiebreak by vibe.
- Tests: the drafter prefers a closer candidate when mixing is equal; never prefers an off-vibe track over a clearly better mix; the person's tracks survive any vibe; old docs/apps unaffected.

## Left to the builder
Exact similarity normalisation and threshold for "off-vibe"; how strength maps into the ranking; suggestion chip wording beyond the listed ones.
