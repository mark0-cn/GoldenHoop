# Write a GoldenHoop guide

[简体中文](writing.zh-CN.md) · [Contribute](../../CONTRIBUTING.md)

Start with a task such as “Open a desktop from Windows”. Say which version it covers, which computer to use and what permissions the reader needs. Readers with a service URL and a token should be able to skip installation. Keep implementation details in the developer guides.

## Write a procedure

1. State the condition before the action. Name the server or client computer and its shell.
2. Use one action per step. Match the actual button or menu label. A name is more useful across versions than a sequence of numbers.
3. Put runnable commands and expected output in separate blocks. Explain placeholders beforehand. Use a disposable account for screenshots and exclude secrets and personal data.
4. Explain how to verify success. An accepted request, a running sandbox and a successful command are different states. For deletion, explain which data survives and how to verify cleanup.
5. Link to the next task and a [specific fix](../troubleshooting.md) if something goes wrong.

## Terms

Call a download an installation package. Describe the worker as the service that runs tasks and the profile as a runtime name, such as `local-gvisor`. Explain technical names the first time they appear. Keep commands, error strings and field names exact. Identify the token used for access and the workspace ID used for resuming a desktop.

## Keep examples consistent

Pair each `.md` guide with a `.zh-CN.md` guide in the same directory. Use the same stable English anchors for common tasks and preserve old anchors when changing headings. Register new pages in `scripts/pages_navigation.py`.

The English download and quickstart guides own the marked snippets. Run `python3 -B scripts/sync_docs.py --write`, then `python3 -B scripts/check.py docs`. Follow the [verification guide](verification.md) to build the site. Check searching for an error, switching versions, copying a command and reading on a phone.
