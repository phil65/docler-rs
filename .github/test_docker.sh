#!/usr/bin/env bash
# Start an image of the server and convert a document: test_docker.sh IMAGE [-docling]
set -euo pipefail
image=$1 variant=${2:-}
report=$(dirname "$0")/../tests/corpus/report.pdf
tmp=$(mktemp -d)

container=$(docker run -d -e DOCLER_API_TOKEN=test -p 127.0.0.1::8000 "$image")
trap 'docker logs "$container"; docker rm -f "$container" >/dev/null; rm -r "$tmp"' EXIT
url=http://$(docker port "$container" 8000/tcp)
curl -sSf --retry 20 --retry-delay 1 --retry-all-errors "$url/health"
echo

convert() { # FILE CONVERTER
    echo "$2: $1"
    curl -sSf --max-time 300 -H "Authorization: Bearer test" \
        -F "file=@$1" -F "converter={\"type\": \"$2\"}" "$url/v1/convert" >"$tmp/out.json"
    jq -e '.document.markdown | test("The field team visited")' "$tmp/out.json"
}

convert "$report" unpdf
if [[ $variant == -docling ]]; then
    # As a picture, so that it takes the OCR.
    docker cp "$report" "$container:/tmp/report.pdf"
    docker exec "$container" docler-rs render /tmp/report.pdf --pages 1 -o /tmp
    docker cp "$container:/tmp/report-p1.png" "$tmp/"
    convert "$tmp/report-p1.png" docling
fi
