# Terminal assets

The console serves these files locally so it also works without a CDN. The MIT licenses are in `LICENSE` and `LICENSE-fit`. The console serves both at `/console/xterm-license.txt`.

| npm package | Files copied from the package | npm tarball integrity |
| --- | --- | --- |
| `@xterm/xterm@6.0.0` | `lib/xterm.mjs`, `css/xterm.css`, `LICENSE` | `sha512-TQwDdQGtwwDt+2cgKDLn0IRaSxYu1tSUjgKarSDkUM0ZNiSRXFpjxEsvc/Zgc5kq5omJ+V0a8/kIM2WD3sMOYg==` |
| `@xterm/addon-fit@0.11.0` | `lib/addon-fit.mjs`, `LICENSE` (renamed to `LICENSE-fit`) | `sha512-jYcgT6xtVYhnhgxh3QgYDnnNMYTcf8ElbxxFzX0IZo+vabQqSPAjC3c1wJrKB5E19VwQei89QCiZZP86DCPF7g==` |

To update, download the exact package tarballs using npm pack with scripts disabled. Verify the tarball hashes, copy the files listed above and run the browser tests with the new pair.
