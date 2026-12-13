#!/usr/bin/env bash
# Rebuild the binary corpus documents from sources/ (needs pandoc, LibreOffice and
# Chrome; SOFFICE and CHROME override the commands, default `libreoffice` and `google-chrome`).
# The outputs are committed: LibreOffice embeds dates and ids, so a rebuild changes bytes
# and usually the expected output too. Rebuild only to add or change a document, then
# review the new expected files (DOCLER_BLESS=1, see README.md).
set -euo pipefail
cd "$(dirname "$0")"
src=sources
# Inside the repo, not /tmp: a snap-packaged LibreOffice cannot read /tmp.
tmp=$(mktemp -d "$PWD/.build.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
soffice() { command "${SOFFICE:-libreoffice}" -env:UserInstallation="file://$tmp/profile" --headless "$@" >/dev/null; }

pandoc "$src/report.md" --resource-path="$src" -o report.docx
pandoc "$src/slides.md" --resource-path="$src" -o slides.pptx
pandoc "$src/long.md" -o "$tmp/long.docx"

soffice --convert-to pdf --outdir . report.docx
soffice --convert-to pdf --outdir . slides.pptx
soffice --convert-to doc --outdir . report.docx
soffice --convert-to ppt --outdir . slides.pptx
soffice --convert-to pdf --outdir "$tmp" "$tmp/long.docx" && mv "$tmp/long.pdf" long.pdf
soffice --convert-to pdf --outdir . "$src/columns.fodt"
soffice --convert-to pdf --outdir . "$src/letterhead.fodt"
soffice --convert-to ods --outdir . "$src/workbook.fods"
soffice --convert-to xlsx --outdir . "$src/workbook.fods"
soffice --convert-to xls --outdir . "$src/workbook.fods"

"${CHROME:-google-chrome}" --headless=new --no-pdf-header-footer --print-to-pdf=layout.pdf "$src/layout.html" 2>/dev/null
