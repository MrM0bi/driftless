Read the staged diff (`git diff --cached`) and generate a conventional commit message.

The format is:

```
<type>(<scope>): <brief description>
  - <detail bullet>
  - <detail bullet>
```

Example:

```
feat(logging/tracing): resolve flag by label/xpath, verify after set, add --debug
  - setLoggingFlag/setTracingFlag now accept label, fieldName, or xpath
    as flag identifier (e.g. "PBX Calls", "PBX0 /log", "PBX0/log")
  - Post-set verification: re-reads flags after set, throws on mismatch
  - Optional skipVerify parameter (default false) to bypass verification
  - --debug flag for --serve mode logs internal HTTP requests and methods
```

Commit types:
- `feat:` — New feature
- `feat!:` — Feature with breaking change (also `BREAKING CHANGE` in body)
- `fix:` — Bug fix or improvement
- `chore:` / `docs:` / `refactor:` / `test:` — Other changes
