# AWS and Google Cloud private VM trials

Use the combined Rust CLI on the operator Mac with OpenSSH, curl, Rex, and the relevant provider CLI on PATH. Rust validates the download and transfers the extracted Rex executable over pinned SSH. The image needs sha256sum and systemd. The standalone fleet binary has no infrastructure permissions. This is a limited trial for testing an isolated Rex host, command execution, and artifact retrieval.

## Plan without deployment

Use an authorized account and a fresh short lowercase name. Choose an AWS region with room for an EC2 Instance Connect Endpoint or a GCP project with Compute and IAP enabled. Coordinate with the project owner before enabling shared services. Planning never enables them.

```sh
rbox login aws --account "$AWS_ACCOUNT" --profile default
rbox create aws-trial --provider aws --account "$AWS_ACCOUNT" --region us-east-1 --plan
rbox login gcp --account "$GCP_PROJECT"
rbox create gce-trial --provider gcp --account "$GCP_PROJECT" --region us-central1 --zone us-central1-a --plan
```

Inspect missing prerequisites, image, machine and billing identifiers. AWS validates the CloudFormation template and checks the caller and regional endpoint inventory. GCP checks the project's billing link, inherited metadata keys, machine type, zone, image and service list. Provider permissions, quota and actual grant eligibility are separate checks. No fallback to a different location or account occurs.

| Trial | Compute and storage | Private transport |
| --- | --- | --- |
| AWS | Amazon Linux 2023, t3.small with standard CPU credits, encrypted 12 GiB gp3 root volume | Dedicated CloudFormation VPC and [EC2 Instance Connect Endpoint](https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/connect-using-eice.html). Only the endpoint security group can reach SSH. |
| GCP | Ubuntu 24.04, e2-small, 12 GiB balanced boot disk | Dedicated VPC and subnet. The [IAP TCP forwarding range](https://cloud.google.com/iap/docs/using-tcp-forwarding) can reach port 22 on the trial tag. |

No external IP, NAT, administrator credentials, attached cloud role or service account. Both use a per-machine SSH key and compare against the host key emitted on the provider serial console. The operator needs permissions to read that console, manage the listed infrastructure and use the tunnel. Before creating infrastructure the operator downloads the official stable Linux amd64 Rex ZIP and verifies its size and SHA-256 against the release manifest. The guest verifies the transferred archive again over pinned SSH. The CLI installs Rex locally on the guest, enables the user service, registers the operator's host and creates a Shell window. The VM needs no outbound internet access for installation. Existing project metadata may be readable by project VMs. Use a dedicated project where possible. No new IAM grants are made by the helper.

These networks have no general internet egress. Use synthetic inputs. GitHub, package downloads, Bedrock, credential renewal and direct links from another cloud coordinator require separate design and approval. The operator tunnel uses the operator's native CLI authentication. No unattended cross-cloud dispatch is implied. Fleet commands still allocate registered capacity only.

## Review funding and launch one smoke test

Verify the grant in the provider console against the exact billing scope in target. Review remaining funds, expiry, applicable products, exclusions, shared usage, taxes, network transfer, compute, disk and cleanup time. Include a conservative upper estimate. Do not proceed with incomplete evidence. A previous offset on a bill proves only that historical usage was credited.

An authorized operator records the review in a private JSON file outside the repository, mode 0600. Copy the complete target object from the current plan. Include these top-level fields.

| Field | Required value |
| --- | --- |
| target | Exact plan target, including the name, account, region and services |
| grant | Non-secret grant reference |
| covered | Boolean true only after checking every relevant service |
| verified_at | Unix seconds, within the previous 15 minutes |
| expires_at | Unix seconds, more than two hours ahead |
| remaining_usd | Verified remaining dollars |
| estimated_upper_usd | Positive reviewed estimate covered by remaining funds |

This is a trusted operator assertion. It cannot check a live provider ledger or reserve funds. Agents must never generate evidence from a plan alone. The helper consumes the file on launch. Use a new name and review for a new trial.

```sh
python3 scripts/private-smoke.py "$RECEIPT"
```

The test checks identity, reopens the same session, runs a non-root calculation, copies back a unique result, checks its contents and requests teardown even on test failure. For an interactive trial use the create command above with `--credit-receipt "$RECEIPT"` in place of `--plan`. Add `--headless` to skip desktop attachment. Save the exact resource identifier in the response.

```sh
rbox doctor aws-trial
rbox open aws-trial
rbox run aws-trial -- hostname
rbox destroy aws-trial --resource "$RESOURCE"
```

## Cleanup

AWS schedules a guest shutdown after 60 minutes with terminate-on-shutdown. A guest boot failure can prevent scheduling. GCP requests automatic deletion after 60 minutes. Neither timer removes the networking infrastructure. Always run destroy and verify provider inventory and subsequent billing. Teardown permanently deletes the disposable guest and its disk.

Recovery state is stored at ~/.local/share/rbox/rbox-NAME/cloud. Preserve that file. AWS cleanup uses the saved stack ARN. GCP deletes resources in reverse order after comparing numeric IDs. An ambiguous create, interruption, missing response or changed ID requires inspection in the provider console. Never infer ownership from a name alone. Successful teardown removes the managed SSH include and key, and retains local audit state. Use a fresh name for another trial.
