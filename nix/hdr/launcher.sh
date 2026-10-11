#!/usr/bin/env bash
# Keep the existing kiosk restrictions and application ID/profile. The parent
# owns SDR recovery even when the Rust app crashes or is killed.
set -u
export GSK_RENDERER=vulkan
export GDK_DEBUG="${GDK_DEBUG:+$GDK_DEBUG,}gl-prefer-gl"
case "${1:-}" in
  --version|-V|--help|-h) exec "@out@/libexec/stremio/stremio" "$@" ;;
esac
"@hdr-output@" sdr || exit 1
child=
cleanup() {
  if [[ -n "$child" ]]; then
    kill "$child" 2>/dev/null || true
    wait "$child" 2>/dev/null || true
  fi
  "@hdr-output@" sdr || true
}
trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
"@out@/libexec/stremio/stremio" "$@" &
child=$!
wait "$child"
status=$?
child=
exit "$status"
