# Windows Search filter for .mdz

`mdz_win_search.dll` lets Windows Search find an `.mdz` by the words inside it
([mdzip-studio#38](https://github.com/mdzip-project/mdzip-studio/issues/38)).
It isn't in Studio's installer yet.

It gives Windows the manifest's title, description, authors and keywords, then
every Markdown document in the archive. A result is the archive, not the
document inside it. The root `README.md` and `AGENTS.md`, which explain the
format, are left out: they would make every archive match the same words. So
are images kept in the text as `data:` addresses.

It reads the archive in memory, writes nothing to disk, and unpacks one
document at a time. Its limits: 128 MB for a file, 1 MB for the manifest,
16 MB for a document (a longer one is left out) and 64 MB of text in all, on
top of mdzip-core's own. A file it can't read is still found by its name.

## Build and test

`rust\build.ps1` builds it with the previews, and `rust\build.ps1 test` tests
both. To try it with Windows Search, in an elevated PowerShell:

```powershell
.\scripts\search-filter.ps1 Install -RestartSearch
.\scripts\search-filter.ps1 Uninstall -RestartSearch
```

Windows Sandbox can't run the search service. There, the filter can only be
loaded through its registration and read directly.

## To check with the search service running

- Windows takes at most four times a file's size in text (`MaxGrowFactor`). An
  `.mdz` is compressed, so the end of a long document may not be found.
- Windows may skip large files (`MaxDownloadSize`, 16 on a standard install).
- The filter process has 100 MB of memory, and a file is read whole.
