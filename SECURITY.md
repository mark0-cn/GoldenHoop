# Security policy

GoldenHoop is pre-release software. Published capability and verification matrices define the tested scope.

Please use [GitHub private vulnerability reporting](https://github.com/mark0-cn/GoldenHoop/security/advisories/new)
for sensitive findings. Include the release or commit, runtime profile, and
impact. Do not include live credentials or unrelated private data in reports.

The trusted boundary includes the host, administrators, control plane, worker, and gateway. Workload code, images, files, and model output are untrusted. Runtime escape resistance requires real-backend validation; language memory safety does not prove containment.
