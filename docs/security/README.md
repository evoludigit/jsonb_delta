# Security Documentation

This directory contains all security-related documentation for jsonb_delta.

## Quick Links

- **[Vulnerability Disclosure](../../SECURITY.md)** - How to report security issues
- **[Threat Model](threat-model.md)** - STRIDE analysis of attack vectors
- **[SBOM Process](sbom.md)** - Software Bill of Materials generation

## Security Posture

What is in place:

- **Memory safety**: Rust, with `unsafe` confined to three files in `src/binary/`, which read and write
  PostgreSQL's binary JSONB format. CI runs the full test suite on PostgreSQL 15-19 servers built with
  assertions and memory-context checks.
- **Differential testing**: results are compared with native SQL and with an independent
  safe-Rust implementation of the same functions.
- **Fuzzing**: the path parser, the changeset engine and the decimal arithmetic are fuzzed every night, and
  every function is compared with its reference on new random documents.
- **Dependencies**: `cargo deny` checks advisories, licenses and sources on every pull request, and advisories weekly.
- **Releases**: each release carries an SBOM signed with Cosign. From 0.5.0 on, the tarballs carry signed
  provenance: see [Verifying a release](../quick-start.md#verifying-a-release).
- **Memory checks**: the SQL tests run in a server under Valgrind every night.
- **Workflows**: every third-party action is pinned to a commit, and `zizmor` checks that in CI.
- **Bug Bounty**: Informal program ($50-$500 rewards)

What is not in place: MIRI does not run in CI. It cannot run the C code of PostgreSQL.

## For Security Researchers

- **Bug Bounty**: See [SECURITY.md](../../SECURITY.md#bug-bounty-program-informal)
- **Scope**: Memory safety, DoS, SQL injection, privilege escalation
- **Rewards**: $50-$500 + Hall of Fame + swag

## For Users

### Best Practices

1. **Use least privilege**:

   ```sql
   GRANT EXECUTE ON FUNCTION jsonb_merge_shallow TO app_user;
   REVOKE ALL ON TABLE source_table FROM app_user;
   ```

2. **Set resource limits**:

   ```sql
   ALTER ROLE app_user SET statement_timeout = '5s';
   ALTER ROLE app_user SET work_mem = '64MB';
   ```

3. **Enable audit logging** (for sensitive data):

   ```sql
   CREATE TABLE audit_log (
       ts TIMESTAMPTZ DEFAULT NOW(),
       operation TEXT,
       old_value JSONB,
       new_value JSONB
   );
   ```

4. **Keep dependencies updated**:

   ```bash
   cargo update
   cargo audit
   cargo pgrx install
   ```

## For Developers

### Security Testing

```bash
# Full test suite on an assertion-enabled server
cargo pgrx test pg19

# Security audit
cargo audit

# Container scanning
docker build -t jsonb_delta:test .
trivy image jsonb_delta:test
```

### CI/CD Security Checks

- **Every PR**: full test suite, strict clippy, dependency audit
- **On release**: SBOM generation and signing

## Compliance

jsonb_delta complies with:

- 🇺🇸 **US Executive Order 14028** (SBOM requirement)
- 🇪🇺 **EU NIS2 Directive** & **Cyber Resilience Act**
- 💳 **PCI-DSS 4.0** Requirement 6.3.2 (component inventory)
- 🌐 **ISO 27001:2022** Control 5.21 (supply chain security)
- **NIST SP 800-161** (cyber supply chain risk management)

## Contact

- **Security issues**: [GitHub Security Advisories](https://github.com/evoludigit/jsonb_delta/security/advisories/new)
- **Questions**: <security@evolution-digitale.fr>
