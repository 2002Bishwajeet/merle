#!/usr/bin/env bash
# Starts the Stalwart fixture in rootless podman on fixed localhost ports and provisions its
# domain. Safe to run again: a running fixture is left as it is.
source "$(dirname "$0")/lib.sh"

if podman container exists "$NAME" 2>/dev/null && ! podman port "$NAME" 587/tcp >/dev/null 2>&1; then
  podman rm -f "$NAME" >/dev/null
fi

case $(podman inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null || echo missing) in
  true) ;;
  false) podman start "$NAME" >/dev/null ;;
  *)
    podman create --name "$NAME" -e STALWART_RECOVERY_ADMIN="$ADMIN" \
      -p "127.0.0.1:$IMAPS_PORT:993" -p "127.0.0.1:$SMTPS_PORT:465" -p "127.0.0.1:$SUBMISSION_PORT:587" -p "127.0.0.1:$HTTP_PORT:8080" \
      "$IMAGE" >/dev/null
    podman cp "$DIR/stalwart.json" "$NAME:/etc/stalwart/config.json"
    podman start "$NAME" >/dev/null
    ;;
esac

ready() { curl -sf -o /dev/null "http://127.0.0.1:$HTTP_PORT/healthz/ready"; }
for _ in $(seq 240); do ready && break; sleep 0.5; done
ready || { echo "fixture: not ready after 120 s" >&2; podman logs --tail 20 "$NAME" >&2; exit 1; }

if ! jmap '[["x:Domain/query",{},"q"]]' | grep -q '"ids":\["'; then
  jmap '[
    ["x:Domain/set",{"create":{"d":{"name":"'"$DOMAIN"'","certificateManagement":{"@type":"Manual"},
      "dkimManagement":{"@type":"Manual"},"dnsManagement":{"@type":"Manual"}}}},"c"],
    ["x:SystemSettings/set",{"update":{"singleton":{"defaultHostname":"mail.'"$DOMAIN"'","defaultDomainId":"#d"}}},"s"]
  ]' >/dev/null
fi
restart=0
# Stalwart has no submission port with STARTTLS by default (its port 25 offers no AUTH).
if ! jmap '[["x:NetworkListener/get",{},"g"]]' | grep -q '"name":"submission"'; then
  jmap '[["x:NetworkListener/set",{"create":{"s":{"name":"submission","bind":{"[::]:587":true},
    "protocol":"smtp","useTls":true,"implicitTls":false}}},"c"]]' >/dev/null
  restart=1
fi
# Stalwart's default inbound throttles (5 connections per second per sender IP, 25 mails per sender
# domain and recipient per hour) fail concurrent and repeated send tests with 452 4.4.5. Destroyed
# defaults come back after a restart, so they are disabled instead, which is idempotent. A running
# server may keep enforcing a throttle it loaded as enabled, so it restarts once after one was.
throttles=$(jmap '[["x:MtaInboundThrottle/query",{},"q"],
  ["x:MtaInboundThrottle/get",{"#ids":{"resultOf":"q","name":"x:MtaInboundThrottle/query","path":"/ids"}},"g"]]')
if grep -q '"enable":true' <<<"$throttles"; then
  object_ids <<<"$throttles" | while read -r id; do
    jmap '[["x:MtaInboundThrottle/set",{"update":{"'"$id"'":{"enable":false}}},"u"]]' >/dev/null
  done
  restart=1
fi
if [ $restart = 1 ]; then
  podman restart "$NAME" >/dev/null
  for _ in $(seq 240); do ready && break; sleep 0.5; done
  ready || { echo "fixture: not ready after restart" >&2; exit 1; }
fi

echo "fixture: up (IMAPS 127.0.0.1:$IMAPS_PORT, SMTPS 127.0.0.1:$SMTPS_PORT, submission 127.0.0.1:$SUBMISSION_PORT)"
