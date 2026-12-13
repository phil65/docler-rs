# HTTP API & Docker

--8<-- "README.md:http"

## A request

```bash
curl -H "Authorization: Bearer change-me" \
  -F file=@report.docx \
  -F 'converter={"type": "undoc"}' \
  http://localhost:8000/v1/convert
```

`file` and `converter` are required; `converter` is a [configuration](configuration.md). The answer:

```json
{
  "document": {
    "markdown": "...",
    "pages": [{"number": 1, "markdown": "..."}],
    "unit": "explicit_break",
    "metadata": {"source": "report.docx", "page_count": 2, "converter": "undoc"}
  },
  "images": [{"id": "img-0", "page": 1, "mime_type": "image/png", "filename": "img-0.png", "content": "<base64>"}]
}
```

[Pages and images](pages.md) explains the fields. `/v1/pdf/metadata` returns `page_count`, `file_size`,
`is_encrypted`, `title`, `author`, and for each page whether it `needs_ocr`.

## Errors

The body is `{"detail": "..."}`.

| Status | |
|---|---|
| 400 | the converter cannot read this type of file, or the request or the PDF is wrong |
| 401 | the token is missing or wrong |
| 403 | the converter is not in `DOCLER_API_CONVERTERS` |
| 413 | larger than `DOCLER_API_MAX_UPLOAD_MB` |
| 422 | the PDF needs a password, or another one |
| 429 | the remote service limits the rate |
| 502 | the remote service or the converter failed |
| 503 | the server has no API key for this converter |
| 504 | timeout |
