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

## What Windows Search does

Seen on Windows 11 on 2026-12-31, with an index of 1.47 million items:

- **Files are found within seconds** of being saved, by words in any document.
  Files from before the filter was installed were read again after the search
  service restarted. A file with a 90 MB picture worked.
- **Windows reads four characters for each byte of the file** (`MaxGrowFactor`)
  and ignores the rest. MDZip's spec has 3.2 and fits; repetitive text can have
  more. For such an archive the filter gives three quarters of that room as
  whole text, then only words that haven't come up yet, so every word can be
  found, though not a phrase near the end.
- **Don't end SearchFilterHost.exe** to replace the DLL. For about six minutes
  after that, Windows indexed new `.mdz` files by name only, and some of them
  stayed that way until they were saved again. Rename the loaded DLL instead,
  as the script now does (not yet tried while the DLL was loaded).
- **Restarting the service is slow with a large index**, and heavy searching
  meanwhile holds it up. An installer shouldn't restart it without asking.
