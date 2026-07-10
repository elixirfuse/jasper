/* ═══════════════════════════════════════════════════════
   JASPER UI — boot_select.js
   Pure cold-start vault selection (EH-0001, single-vault scope).
   Loaded before main.js; no dependencies so it stays unit-testable
   in isolation (main.js is not headless-loadable — it auto-runs boot).
   ═══════════════════════════════════════════════════════ */

'use strict';

// Pick the ONE vault to reopen on cold start from `api.listVaults()` output
// (each entry: { id, path, ts, open }).
//
// EH-0001 / ADR-0001 (accepted, single-vault scope): the registry flags at
// most one vault `open: true` at a time — teardown clears the prior vault on
// every switch; a normal app-quit leaves it set, an explicit "Close vault"
// clears it. So the last-active vault is the `open: true` one, and that is
// what we reopen. The `newest ts` reduce is defensive only: it disambiguates
// a corrupt registry that somehow flags more than one open, so we still open
// exactly ONE (multi-different-vault reopen is deferred — see ADR-0001).
//
// Fallback: when nothing is flagged open (e.g. registry migrated from before
// the flag existed) but exactly one vault is registered, open it — preserving
// the pre-existing single-registered-vault convenience.
//
// Returns the chosen vault entry, or null when nothing should auto-open.
function pickBootVault(vaults) {
  if (!Array.isArray(vaults) || vaults.length === 0) return null;
  const open = vaults.filter(v => v && v.open);
  if (open.length > 0) {
    return open.reduce((a, b) => ((b.ts || 0) > (a.ts || 0) ? b : a));
  }
  return vaults.length === 1 ? vaults[0] : null;
}

// Exposed for headless tests (index.html loads plain scripts into one global
// scope, so a bare function declaration is already global in the app).
if (typeof window !== 'undefined') window.pickBootVault = pickBootVault;
