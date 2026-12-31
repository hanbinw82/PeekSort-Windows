# Security Policy

## Supported Versions

Security fixes are applied to the latest release on the `main` branch.

## Reporting a Vulnerability

PeekSort parses untrusted local files (archives, documents, media, databases) and executes filesystem operations (move, rename, Recycle Bin). We take parser safety (e.g., zip slip, decompression bombs, memory exhaustion, path traversal) and filesystem safety seriously.

If you discover a security vulnerability, **please do not open a public issue**. Instead, report it privately via GitHub Security Advisories:

- Go to the **Security** tab of this repository and click **Report a vulnerability**.

Please include:
- A clear description of the vulnerability and impact
- Reproduction steps or a minimal proof-of-concept sample file (if applicable)
- Your Windows version and PeekSort version

We aim to acknowledge reports within 72 hours and provide a fix or mitigation plan promptly.
