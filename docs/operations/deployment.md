# Deployment

The API and the worker run as Docker containers on one EC2 server, behind the nginx that is already there. GitHub Actions builds one image per commit and stores it in ECR; staging and production run the same image.

```
GitHub Actions ── image ──► ECR
      │                      │ pull
      │ Systems Manager      ▼
      └──────────► deploy.sh on the server
                             │
        nginx ──► api-blue :8201  or  api-green :8202      worker :9201
```

A deploy starts the new image in the idle slot, waits until it is ready, replaces the worker, then points nginx at the new slot. Requests already running finish on the old one. If the new image does not become ready, nothing moves.

| File | Use |
|---|---|
| [`Dockerfile`](../../Dockerfile) | One image with both binaries |
| [`deploy/compose.yml`](../../deploy/compose.yml) | The two API slots and the worker |
| [`deploy/deploy.sh`](../../deploy/deploy.sh) | Deploy, roll back, status |
| [`deploy/mulearn.env.example`](../../deploy/mulearn.env.example) | The server's settings, with every job listed |
| [`deploy/nginx/mulearn-api.conf`](../../deploy/nginx/mulearn-api.conf) | The API host in nginx |
| [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) | Checks every push and pull request; builds the image on `dev`, `staging` and `master` |
| [`.github/workflows/deploy.yml`](../../.github/workflows/deploy.yml) | Deploys an image, started by hand |

The image is a plain `dist` build. The profile-guided build ([pgo.md](pgo.md)) needs the training databases, so CI does not make it. An image build from nothing took 18 minutes on a 12-core machine with 9 GB for it.

## Set up AWS (once)

1. **ECR:** a private repository, for example `mulearn-backend`, with immutable tags and a lifecycle rule that keeps the last 30 images.
2. **GitHub as an identity provider:** add `token.actions.githubusercontent.com` to IAM, audience `sts.amazonaws.com`. No AWS key is stored in GitHub.
3. **Build role:** may push to that one ECR repository. Trust only the subjects `repo:gtech-mulearn/mulearn-backend-rust:ref:refs/heads/dev`, `…/staging` and `…/master`.
4. **Deploy role, one per environment:** may call `ssm:SendCommand` on that one instance with the document `AWS-RunShellScript`, and `ssm:GetCommandInvocation`. Trust only the subject `repo:gtech-mulearn/mulearn-backend-rust:environment:staging`, or `…:environment:production`. This role runs commands as root on the server, so keep the trust exact: the repository is public.
5. **Instance role:** `AmazonSSMManagedInstanceCore` and read access to the ECR repository.

## Set up GitHub (once)

Repository variables: `AWS_REGION`, `AWS_ECR_REPOSITORY` (the name) and `AWS_BUILD_ROLE_ARN`. Until `AWS_ECR_REPOSITORY` is set, CI checks the code and builds no image.

Environments `staging` and `production`, each with the variables `AWS_REGION`, `AWS_DEPLOY_ROLE_ARN`, `INSTANCE_ID` and `IMAGE_REPOSITORY` (the full address, `<account>.dkr.ecr.<region>.amazonaws.com/mulearn-backend`). Give `production` required reviewers and allow only the `master` branch.

## Set up the server (once)

1. Install Docker with the compose plugin, the AWS Systems Manager agent and `amazon-ecr-credential-helper`. Set `{"credsStore": "ecr-login"}` in `/root/.docker/config.json`.
2. Copy `compose.yml` and `deploy.sh` to `/opt/mulearn/`, owned by root. Copy them again when they change; a deploy does not update them.
3. Copy `mulearn.env.example` to `/opt/mulearn/mulearn.env` and fill it in. Then `chown 10001 mulearn.env` and `chmod 400 mulearn.env`: the containers run as user 10001.
4. Let user 10001 write the media folder: `chown -R 10001:10001 /var/www/mulearnbackend/media`. For another folder, set `MEDIA_DIR` in `/opt/mulearn/.env`, which compose reads.
5. If MySQL or Redis runs on this server, make it listen on Docker's bridge address as well as 127.0.0.1, and keep both ports closed in the security group.
6. Check that MySQL allows enough connections: up to 32 for each API slot, both during a deploy, and up to 32 for the worker (`MULEARN_RS_DB_MAX_CONNECTIONS`).

## Deploy

1. Run the database scripts the release needs, from the `db-scripts` repository. `deploy.sh` never changes the database.
2. In GitHub, run the **Deploy** workflow with the environment and the full commit id. Or on the server:

   ```sh
   sudo /opt/mulearn/deploy.sh <account>.dkr.ecr.<region>.amazonaws.com/mulearn-backend:<commit>
   ```

3. Check `deploy.sh --status`, then the API through nginx.

Deploy to staging first, then the same commit to production. After a change to `mulearn.env`, deploy the running image again: containers read the file when they start.

**Roll back** with the workflow's *roll back*, or `deploy.sh --rollback`. It deploys the image that served before. It does not undo database scripts, so each script must also work with the previous release.

## First release (the switch)

The first production release replaces the previous backend in one step, in a maintenance window. Rehearse all of it on staging, with a copy of the data.

**Before the window**

1. Set up the server as above. `SECRET_KEY` and the database are the ones the authserver and the previous backend use.
2. Deploy the API only: `deploy.sh --api-only <image>`. It serves on 127.0.0.1:8201 and gets no traffic, because nginx does not load the new site yet.
3. Prepare the nginx site from [`mulearn-api.conf`](../../deploy/nginx/mulearn-api.conf). Compare it with the live site: every path that goes to the authserver today must still go there.
4. Release the dashboard and authserver versions that belong to this backend at the same time as the switch.

**In the window**

1. Stop the scheduler of the previous backend, let its workers empty the queue, then stop them. A job must never run in both.
2. Stop the previous API and back up the database.
3. Run the database scripts. Then fill the permission tables, if this release uses them ([roles-seed.md](roles-seed.md)).
4. Run `deploy.sh <image>`. It starts the worker, which starts the schedules.
5. Put the nginx site in place, `nginx -t`, `nginx -s reload`.
6. Check sign-in, a profile, a leaderboard, a picture upload, one mail, and the worker's log.

**If it fails:** put the old nginx site back, run `docker compose stop worker` with `IMAGE` set, and start the previous backend with its workers and scheduler. Keep it installed until the new one has run for two weeks.

## Watch

- `docker ps` shows each container's health. Logs are JSON on stdout: `docker logs mulearn-worker-1`. To keep them in CloudWatch, change `logging` in `compose.yml` to the `awslogs` driver and give the instance role `logs:CreateLogStream` and `logs:PutLogEvents`.
- An image takes about 420 MB on disk. Remove old ones now and then with `docker image prune -a --filter until=720h`; images of the two slots and the worker are kept, so a roll back still works.
- `/metrics` answers on 127.0.0.1 only: 8201 or 8202 for the API, 9201 for the worker. Alert on 5xx answers, `mulearn_panics_total`, `mulearn_worker_dropped_total` and failed jobs ([configuration.md](../architecture/configuration.md#operational-endpoints)).
