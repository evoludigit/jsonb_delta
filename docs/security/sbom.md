# Software Bill of Materials

Each [release](https://github.com/evoludigit/jsonb_delta/releases) has a list of the Rust crates it is built from, in the
[CycloneDX](https://cyclonedx.org) 1.6 format:

| File | Content |
| --- | --- |
| `jsonb_delta-X.Y.Z-sbom.json` | The list: name, version, license and package URL of each crate |
| `jsonb_delta-X.Y.Z-sbom.json.sha256` | Its checksum |
| `jsonb_delta-X.Y.Z-sbom.json.sig`, `.pem` | Its signature and certificate |

The certificate belongs to this repository's release workflow, not to a person or key. This checks it with
[Cosign](https://docs.sigstore.dev/cosign/system_config/installation/):

```bash
cosign verify-blob \
  --signature jsonb_delta-X.Y.Z-sbom.json.sig \
  --certificate jsonb_delta-X.Y.Z-sbom.json.pem \
  --certificate-identity-regexp '^https://github.com/evoludigit/jsonb_delta/' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  jsonb_delta-X.Y.Z-sbom.json
```

Scanners such as Grype, Trivy and Dependency-Track can read the list to look for known vulnerabilities.

[`sbom-generation.yml`](../../.github/workflows/sbom-generation.yml) makes these files. To make the list yourself:

```bash
cargo install --locked cargo-sbom --version 0.10.0
cargo sbom --output-format cyclone_dx_json_1_6 > sbom.json
```
