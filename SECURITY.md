# Security and reporting

Send a minimal synthetic reproduction privately to the repository maintainer. Use GitHub private vulnerability reporting when enabled. Keep account IDs, invoices, hostnames, login links, credentials and session logs out of public issues. Revoke exposed credentials at their issuer.

Run provider tools on a trusted operator machine. Treat any terminal with Rex server access as able to execute commands under that OS account. Keep separate trust domains on separate hosts. Never expose an anonymous listener, forward a personal SSH agent or mount operator credential directories in a sandbox. Keep provider control and model access separate. A cloud login on the operator does not renew a worker's credentials.

Use dedicated resources, explicit account and region selectors, private state directories and synthetic tests. Provider login, authorization, billing coverage and the ability to recover after suspension are independent checks. Review cleanup in the provider console after an interrupted run. No adapter offers an enforceable dollar cap.
