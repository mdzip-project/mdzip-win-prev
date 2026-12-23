# The preview page's scripts

Built from [`web/`](../../../web/) and embedded in `mdz.WinPrev.dll`; the
preview serves them from memory. Don't edit them here.

- `preview.js` is MDZip's read-only reading view (`@mdzip/editor`), the same
  one MDZip Studio and mdzip.org use, so a preview looks like the document
  does in Studio.
- `mermaid.min.js` draws diagrams. The page loads it only for a document that
  has one.
- `versions.txt` says which versions they were built from.

To update them, change the version in `web/package.json` (keep
`@mdzip/editor` on the version MDZip Studio ships), then in `web/`:

```
npm install
npm run build
```

and commit what changed here.
