#!/usr/bin/env bash
# Regenerates crates/pdf-core/tests/fixtures/*. Requires qpdf (brew install qpdf).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
FIX="$ROOT/crates/pdf-core/tests/fixtures"
LIB="${PDFIUM_LIB_DIR:-$ROOT/vendor/pdfium/lib}"
mkdir -p "$FIX"

cargo run -q -p pdf-core --example make_fixtures -- "$LIB" "$FIX/three_pages.pdf"
rm -f "$FIX/encrypted.pdf"
qpdf --encrypt secret secret 256 -- "$FIX/three_pages.pdf" "$FIX/encrypted.pdf"
rm -f "$FIX/owner_only.pdf"
qpdf --encrypt --user-password= --owner-password=owner --bits=256 -- "$FIX/three_pages.pdf" "$FIX/owner_only.pdf"
printf 'hello, this is not a pdf' > "$FIX/not_a_pdf.pdf"
head -c 400 "$FIX/three_pages.pdf" > "$FIX/truncated.pdf"

# Text-block fixtures: embedded Noto (Type0, Identity-H), Helvetica and a Latin-only subset.
cargo run -q -p pdf-core --example make_text_fixtures -- "$LIB" "$FIX"
rm -f "$FIX/text_encrypted.pdf"
qpdf --encrypt secret secret 256 -- "$FIX/text_blocks.pdf" "$FIX/text_encrypted.pdf"

# Outline fixtures: hand-written PDF, xref rebuilt by qpdf (exit 3 = warnings, accepted).
# $1 = extra /Next entry for the last top-level item ("" or "/Next 7 0 R").
write_outline_pdf() {
  local out="$1" cycle="$2" raw
  raw="$(mktemp)"
  cat > "$raw" <<PDF
%PDF-1.7
1 0 obj
<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R >>
endobj
2 0 obj
<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>
endobj
3 0 obj
<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>
endobj
4 0 obj
<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>
endobj
5 0 obj
<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>
endobj
6 0 obj
<< /Type /Outlines /First 7 0 R /Last 9 0 R /Count 3 >>
endobj
7 0 obj
<< /Title (Chapter 1) /Parent 6 0 R /Next 9 0 R /First 8 0 R /Last 8 0 R /Count 1 /Dest [3 0 R /Fit] >>
endobj
8 0 obj
<< /Title (Section 1.1) /Parent 7 0 R /Dest [4 0 R /Fit] >>
endobj
9 0 obj
<< /Title <FEFF0413043B0430043204300020003300> /Parent 6 0 R /Prev 7 0 R $cycle /A << /S /GoTo /D [5 0 R /XYZ 0 792 0] >> >>
endobj
trailer
<< /Root 1 0 R /Size 10 >>
%%EOF
PDF
  rm -f "$out"
  qpdf "$raw" "$out" || [ $? -eq 3 ]
  rm -f "$raw"
}
write_outline_pdf "$FIX/outline.pdf" ""
write_outline_pdf "$FIX/outline_cycle.pdf" "/Next 7 0 R"
