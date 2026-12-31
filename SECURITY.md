# Security

Wharfterm holds passwords and keys and talks to servers you may not fully trust, so
security reports are taken seriously and are very welcome.

## Supported versions

Fixes go into the newest release only. Please check that the problem is still
there in the [latest release](https://github.com/majidninja/wharfterm/releases/latest)
before you report it.

## Reporting a problem

Please do not open a public issue for a security problem. Report it privately:

1. Open the [Security tab](https://github.com/majidninja/wharfterm/security) of the
   repository.
2. Press **Report a vulnerability** and fill in the form.

Only the maintainer sees the report. It helps to include:

- the version of Wharfterm (`wharfterm --version`) and your operating system;
- what an attacker needs: a server you connect to, a file you import, a program
  on your own machine;
- the steps that show the problem, and what happens.

## What happens next

You get an answer within a week. If the report is confirmed, a fix is prepared
in private, a new version is released, and the
[changelog](CHANGELOG.md) says what was fixed. You are named there if you want
to be.

## What counts

Anything that lets someone else read or use what Wharfterm keeps for you, or do
something on your machine that you did not ask for. For example:

- a server, or text it prints, that gets a saved password meant for another
  server, writes a file outside the folder you chose, or runs a program on your
  machine;
- a host key that is trusted without your say;
- an imported file that makes Wharfterm run something;
- secrets that end up in a config file, a log or an export.

Problems that need an attacker who already controls your user account or your
machine are out of scope, and so are problems in the servers you connect to.
Ordinary bugs belong in the [issues](https://github.com/majidninja/wharfterm/issues).
