#!/usr/bin/env bash
# Safety gate (SPEC section 11): live signing or sending code may exist ONLY under engine/src/live/.
# Exits non-zero if any such pattern is found anywhere else in the source trees.
set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT" || exit 2

PATTERNS='sendTransaction|send_transaction|sendRawTransaction|send_raw_transaction|Keypair::from|Keypair\.fromSecretKey|trade-local|signTransaction|sign_transaction'
DIRS=()
for d in engine/src app/src-tauri/src app/src; do
  [ -d "$d" ] && DIRS+=("$d")
done
[ ${#DIRS[@]} -eq 0 ] && { echo "live-gate: no source dirs found"; exit 0; }

HITS="$(grep -rnE --include='*.rs' --include='*.ts' --include='*.tsx' --include='*.js' --include='*.jsx' \
  --exclude-dir=node_modules --exclude-dir=target --exclude-dir=dist \
  "$PATTERNS" "${DIRS[@]}" 2>/dev/null | grep -v '^engine/src/live/')"

if [ -n "$HITS" ]; then
  echo "live-gate FAILED: live signing/sending pattern found outside engine/src/live/:" >&2
  echo "$HITS" >&2
  exit 1
fi

# Stocks (added later, only ever more strict): no stock order submit path at all outside engine/src/live/, and no reference to the
# live (non paper) Alpaca trading host. The paper host and the data hosts do not match the second pattern.
STOCK_PATTERNS='/v2/orders|(^|[^a-zA-Z.-])api\.alpaca\.markets|alpaca[_-]?live|submit_order|place_order'
SHITS="$(grep -rnE --include='*.rs' --include='*.ts' --include='*.tsx' --include='*.js' --include='*.jsx' \
  --exclude-dir=node_modules --exclude-dir=target --exclude-dir=dist \
  "$STOCK_PATTERNS" "${DIRS[@]}" 2>/dev/null | grep -v '^engine/src/live/')"
if [ -n "$SHITS" ]; then
  echo "live-gate FAILED: stock order or live Alpaca host pattern found outside engine/src/live/:" >&2
  echo "$SHITS" >&2
  exit 1
fi
echo "live-gate ok: no live signing/sending code outside engine/src/live/"
exit 0
