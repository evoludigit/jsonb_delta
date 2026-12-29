# Security Policy

## Supported Versions

Fixes are released for the latest version only. [Releases](https://github.com/evoludigit/jsonb_delta/releases) lists
them.

## Reporting a Vulnerability

We take security vulnerabilities seriously. If you discover a security issue in jsonb_delta, please follow these steps:

### 1. Do NOT Open a Public Issue

Please do not report security vulnerabilities through public GitHub issues.

### 2. Report via GitHub Security Advisories (Recommended)

**[Create a Security Advisory](https://github.com/evoludigit/jsonb_delta/security/advisories/new)**

If you prefer email, send details to: **<security@evolution-digitale.fr>**

### 3. What to Include

Please include:
- Description of the vulnerability
- PostgreSQL version(s) affected
- Steps to reproduce the issue
- SQL queries or Rust code demonstrating the vulnerability
- Potential impact (data corruption, DoS, privilege escalation, etc.)
- Suggested fix (if any)

### 4. Response Timeline

- **Initial Response**: Within 48 hours
- **Vulnerability Assessment**: Within 7 days
- **Fix Timeline**:
  - **CRITICAL**: 7 days
  - **HIGH**: 14 days
  - **MEDIUM**: 30 days
  - **LOW**: 90 days

## Disclosure Policy

When we receive a security report:

1. **Acknowledge** (within 48 hours)
2. **Investigate** and confirm the issue (within 7 days)
3. **Develop a fix** (timeline depends on severity)
4. **Prepare security advisory** (CVE request if applicable)
5. **Release patched version**
6. **Publicly disclose** (coordinated with reporter)

We aim to coordinate disclosure with the reporter and follow responsible disclosure practices.

## Known Vulnerabilities

[Security advisories](https://github.com/evoludigit/jsonb_delta/security/advisories) lists those that have been
disclosed. To hear of new ones, watch the repository.

## Bug Bounty Program (Informal)

We appreciate security research! While we don't have a formal bug bounty platform yet, we offer:

### Rewards

- **Hall of Fame**: Public recognition in this file and release notes
- **Swag**: jsonb_delta t-shirt and stickers (for significant findings)
- **Reference Letter**: Professional reference for your security research portfolio
- **Negotiable Bounty**: $50-$500 for severe vulnerabilities (budget permitting)

### Scope

**In Scope** ✅:
- Memory safety issues (buffer overflow, use-after-free, undefined behavior)
- SQL injection via JSONB manipulation
- Denial of service (infinite loops, memory exhaustion, algorithmic complexity)
- Privilege escalation
- Data corruption vulnerabilities
- Supply chain attacks (dependency vulnerabilities)

**Out of Scope** ❌:
- PostgreSQL core vulnerabilities (report to PostgreSQL Security)
- Social engineering attacks
- Physical attacks
- Issues in example/test code (non-production)
- Vulnerabilities requiring physical access to the server

### Severity Guidelines

| Severity | Impact | Example | Bounty |
|----------|--------|---------|--------|
| **CRITICAL** | Remote code execution, data corruption | Memory safety issue allowing arbitrary SQL | $300-$500 |
| **HIGH** | DoS, information disclosure | Crash with malicious JSONB input | $100-$300 |
| **MEDIUM** | Limited DoS, minor info leak | Performance degradation with specific input | $50-$100 |
| **LOW** | Informational, best practice | Improvement suggestion | Recognition |

### Rules

1. **Report privately** via [GitHub Security Advisories](https://github.com/evoludigit/jsonb_delta/security/advisories/new)
2. **Allow time to fix** (90 days coordinated disclosure)
3. **No testing on production systems** (use your own PostgreSQL instance)
4. **One issue per report** (separate reports for separate vulnerabilities)
5. **Provide proof-of-concept** (SQL queries, reproduction steps)

## More

- [What is checked, and how to use the extension safely](docs/security/README.md)
- [Threat model](docs/security/threat-model.md)
- [Software bill of materials](docs/security/sbom.md)

Questions that are not about a vulnerability can go to <security@evolution-digitale.fr>.
