/* ═══════════════════════════════════════════════════════
   JASPER UI — physics.js
   Force-directed layout tick for the graph view (EH-0018).

   One pure function, `stepGraphPhysics(nodes, edges, alpha, W, H)`,
   that advances a force simulation by a single frame. Called from
   graph.js's rAF loop while `state.alpha > ALPHA_MIN`. The sim cools
   via alpha decay (caller multiplies alpha each tick); once it falls
   below ALPHA_MIN the caller stops calling this and the graph sits
   still — pan/zoom keep redrawing, but no more physics work runs.

   Forces (each scaled by `alpha` so they fade as the sim cools):
   - Repulsion (Coulomb-like): every node pair pushes apart with
     k_repel / dist². Capped near dist→0 so two coincident nodes don't
     explode to infinity. O(n²) — fine for personal-size vaults (n < ~500);
     Barnes-Hut is the documented escalation path if a real-vault profile
     ever shows jank, NOT a speculative swap.
   - Spring (Hooke): each edge pulls its endpoints toward `link_rest` px
     with k_link * (dist - link_rest). Weighted edges pull harder (w in
     the force, matching how the cache already weights multi-links).
   - Centering: gentle pull toward (W/2, H/2) so the whole structure
     drifts to the middle of the canvas rather than crawling off-edge.
   - Damping: vx *= damping each tick (0.6 — matches Obsidian's
     d3-force-fallback coefficient) so the sim loses energy and settles.
   - Position clamp: nodes stay inside [margin, W-margin] × [margin, H-margin]
     so nothing renders off-canvas while the sim is still hot.

   Pure over (nodes, edges, W, H): mutates node {x, y, vx, vy} in place,
   reads no globals, has no side effects beyond that mutation. Standalone
   so the headless fixture can drive it directly to verify settling.

   No new dependency — hand-rolled to match the project ethos ("don't add
   deps speculatively", see TODO.md §12). d3-force stays the documented
   escalation path, not the starting point.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Tunables. Chosen by analogy to d3-force defaults, scaled to the canvas's
// 6–14px node radii. Exposed (no underscore) so the headless fixture can read
// ALPHA_MIN to assert the sim actually cooled.
const PHYS = {
  k_repel:    600,    // repulsion numerator — higher = nodes spread more
  link_rest:  100,    // spring rest length in px — target edge length
  k_link:     0.08,   // spring stiffness — higher = linked nodes snap together faster
  k_center:   0.015,  // centering pull — higher = structure hugs the canvas center
  damping:    0.6,    // velocity retention per tick (matches Obsidian's d3-force fallback)
  margin:     24,     // canvas edge margin for the position clamp
  max_force:  50,     // per-axis force cap per tick — stops singularities flinging nodes
};
const ALPHA_MIN = 0.005; // below this the caller skips physics; sim is settled

/// Advance the force simulation by one frame. Mutates each node's {x, y, vx, vy}
/// in place; `edges` is read-only ({ a, b, w } where a/b are node refs, w is the
/// integer link weight ≥1 — same shape graph.js's resolvedEdges already carries).
/// `alpha` is the current cooling multiplier (1.0 hot → ALPHA_MIN settled); the
/// caller owns alpha decay, this function only reads it.
///
/// `nodes` is the active (filter-applied) set — hidden folders' nodes aren't
/// simulated, so toggling a folder back on re-heats and re-settles cleanly.
function stepGraphPhysics(nodes, edges, alpha, W, H) {
  if (nodes.length === 0) return;
  const cx = W / 2, cy = H / 2;
  const { k_repel, link_rest, k_link, k_center, damping, margin, max_force } = PHYS;

  // Repulsion: every pair pushes apart. O(n²) — the documented bottleneck;
  // fine at personal-vault scale, escalation path is Barnes-Hut.
  for (let i = 0; i < nodes.length; i++) {
    const a = nodes[i];
    for (let j = i + 1; j < nodes.length; j++) {
      const b = nodes[j];
      let dx = a.x - b.x;
      let dy = a.y - b.y;
      let d2 = dx * dx + dy * dy;
      // Avoid div-by-zero: treat two coincident nodes as 1px apart along x.
      if (d2 < 1) { d2 = 1; if (dx === 0 && dy === 0) dx = 1; }
      const d = Math.sqrt(d2);
      // Force magnitude = k_repel / d²; split across dx/dy by the unit vector.
      let f = (k_repel / d2) * alpha;
      if (f > max_force) f = max_force;
      const fx = (dx / d) * f;
      const fy = (dy / d) * f;
      a.vx += fx; a.vy += fy;
      b.vx -= fx; b.vy -= fy;
    }
  }

  // Spring: each edge pulls its endpoints toward link_rest px apart.
  // Weighted edges pull proportionally harder (a 3-link edge is a stiffer spring).
  for (const { a, b, w } of edges) {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let d = Math.sqrt(dx * dx + dy * dy);
    if (d < 1) { d = 1; if (dx === 0 && dy === 0) dx = 1; }
    // Displacement past rest length, scaled by stiffness, weight, and alpha.
    const disp = ((d - link_rest) / d) * k_link * (w || 1) * alpha;
    // Cap per-axis like repulsion: a high-weight or far-stretched edge can
    // otherwise inject velocity well past max_force and overshoot, oscillating
    // against the position clamp instead of settling.
    let fx = dx * disp;
    let fy = dy * disp;
    if (fx > max_force) fx = max_force; else if (fx < -max_force) fx = -max_force;
    if (fy > max_force) fy = max_force; else if (fy < -max_force) fy = -max_force;
    a.vx += fx; a.vy += fy;
    b.vx -= fx; b.vy -= fy;
  }

  // Centering + integrate + damp + clamp. Centering pulls toward the canvas
  // midpoint; integration moves the node by its velocity; damping bleeds energy
  // so the sim settles; the clamp keeps everything on-screen while it's still hot.
  for (const n of nodes) {
    n.vx += (cx - n.x) * k_center * alpha;
    n.vy += (cy - n.y) * k_center * alpha;
    n.vx *= damping;
    n.vy *= damping;
    n.x += n.vx;
    n.y += n.vy;
    if (n.x < margin)        n.x = margin;
    else if (n.x > W - margin) n.x = W - margin;
    if (n.y < margin)        n.y = margin;
    else if (n.y > H - margin) n.y = H - margin;
  }
}
