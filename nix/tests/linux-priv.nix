# NixOS VM test for K-3, K-3a and the worker user: with cylinder's module, the worker cannot read
# the App key or write cylinder's state, sudo runs `cy-priv` only without arguments, the worker
# cannot grant, and the orchestrator's grant lets the worker's credential helper mint a token
# through sudo. A job the orchestrator starts with `cy run` runs as the worker, keeps none of
# the orchestrator's environment, cannot call orchestrator operations and still mints through its
# lease; only orchestrators may run commands as the worker.
#
#   nix build .#checks.x86_64-linux.linux-priv     (needs a Linux builder)
self:
{ pkgs, ... }:
let
  # Just enough of GitHub for an app-bot grant: the installation lookup, an installation token
  # and its revocation.
  fakeGithub = pkgs.writers.writePython3Bin "fake-github" { flakeIgnore = [ "E501" ]; } ''
    import json
    import time
    from http.server import BaseHTTPRequestHandler, HTTPServer

    MINTED = []


    class Handler(BaseHTTPRequestHandler):
        def reply(self, status, body=None):
            data = b"" if body is None else json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def app_jwt(self):
            return self.headers.get("Authorization", "").startswith("Bearer ")

        def do_GET(self):
            if self.path == "/repos/acme/app/installation" and self.app_jwt():
                self.reply(200, {"id": 11, "account": {"login": "acme", "id": 1001}})
            elif self.path == "/app" and self.app_jwt():
                self.reply(200, {"id": 77, "slug": "ada-devbox"})
            else:
                self.reply(404, {"message": "Not Found", "status": "404"})

        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            self.rfile.read(length)
            if self.path == "/app/installations/11/access_tokens" and self.app_jwt():
                token = "ghs_vmtest%04dabcdefghij" % (len(MINTED) + 1)
                MINTED.append(token)
                expires = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 3600))
                self.reply(201, {"token": token, "expires_at": expires})
            else:
                self.reply(404, {"message": "Not Found", "status": "404"})

        def do_DELETE(self):
            self.reply(204)


    HTTPServer(("127.0.0.1", 8080), Handler).serve_forever()
  '';

  # A job: says who it runs as and tries the orchestrator operations on another grant.
  job = pkgs.writeShellScript "cylinder-job" ''
    other=$1
    echo "user=$(id -un)"
    echo "home=$HOME"
    echo "gh=$(command -v gh)"
    try() {
      name=$1
      shift
      if out=$("$@" 2>&1); then verdict=allowed; else verdict=refused; fi
      echo "$name=$verdict $(printf '%s' "$out" | tr '\n' ' ')"
    }
    try grant cy --json grant w9 --repo acme/app
    try list cy --json grant list
    try resume cy --json grant resume "$other"
    try approve cy --json approve "$other" --quote "yes ABCDEF"
    try end-other cy --json grant end "$other"
    if printf 'protocol=http\nhost=127.0.0.1:8080\npath=acme/app.git\n' \
      | cy git-credential get --grant "$CYLINDER_GRANT" | grep -q '^password=ghs_vmtest'; then
      echo mint=ok
    else
      echo mint=failed
    fi
    if ls /home/orch >/dev/null 2>&1; then echo orch-home=readable; else echo orch-home=closed; fi
    echo "leak=''${ORCH_SECRET:-none}"
  '';
in
{
  name = "cylinder-linux-priv";

  nodes.box =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.cylinder ];
      users.users.orch.isNormalUser = true;
      users.users.agent.isNormalUser = true;
      services.cylinder = {
        enable = true;
        box = "devbox";
        # `orch` reaches cy-priv as an orchestrator, `cylinder-worker` (the default worker) as
        # the user jobs run as; `agent` may run cy-priv but is neither.
        users = [ "agent" ];
        orchestrators = [ "orch" ];
        settings = {
          identity = {
            name = "Ada Dev";
            email = "ada@example.com";
          };
          plugins.github-app.config = {
            mode = "app-bot";
            api_url = "http://127.0.0.1:8080";
            web_url = "http://127.0.0.1:8080";
            owner = "ada";
            accounts.acme = 1001;
          };
        };
      };
      systemd.services.fake-github = {
        wantedBy = [ "multi-user.target" ];
        serviceConfig.ExecStart = "${fakeGithub}/bin/fake-github";
      };
      environment.systemPackages = [
        pkgs.openssl
        pkgs.python3
        pkgs.sqlite
      ];
    };

  testScript = ''
    import json

    box.wait_for_unit("multi-user.target")
    box.wait_for_unit("fake-github.service")
    box.wait_for_open_port(8080)

    # The box's App, stored as `cy-priv receive` stores it: a 0600 file owned by cylinder.
    box.succeed("install -d -m 0700 -o cylinder -g cylinder /var/lib/cylinder/root")
    box.succeed("openssl genrsa -out /root/app.pem 2048")
    box.succeed(
        "python3 -c 'import json,sys; print(json.dumps({\"box\": \"devbox\", \"app_id\": 77, "
        "\"slug\": \"ada-devbox\", \"client_id\": \"Iv1vmtest\", \"html_url\": None, "
        "\"client_secret\": \"vm-client-secret\", \"key_pem\": open(\"/root/app.pem\").read(), "
        "\"stored_at\": 0}))' > /var/lib/cylinder/root/app.json"
    )
    box.succeed("chown cylinder:cylinder /var/lib/cylinder/root/app.json")
    box.succeed("chmod 0600 /var/lib/cylinder/root/app.json")
    box.succeed("rm /root/app.pem")

    worker = "su cylinder-worker -c"

    with subtest("the worker user exists and joins cylinder-agents"):
        box.succeed("id -nG cylinder-worker | grep -qw cylinder-agents")
        box.succeed("test \"$(stat -c %U:%a /var/lib/cylinder-worker)\" = cylinder-worker:700")
        box.succeed("grep -qx 'worker = \"cylinder-worker\"' /etc/cylinder/cylinder.toml")

    with subtest("the worker cannot read root material or the state"):
        box.fail(f"{worker} 'cat /var/lib/cylinder/root/app.json'")
        box.fail(f"{worker} 'ls /var/lib/cylinder'")

    with subtest("sudo runs cy-priv only without arguments"):
        box.fail(f"{worker} 'sudo -n -u cylinder /run/current-system/sw/bin/cy-priv --state-dir /tmp/x'")
        box.fail(f"{worker} 'sudo -n -u cylinder /run/current-system/sw/bin/cy gc'")
        box.fail(f"{worker} 'sudo -n -u cylinder /bin/sh -c id'")
        box.succeed("test ! -e /tmp/x")

    with subtest("the worker is no orchestrator"):
        out = box.fail(f"{worker} 'cy --json grant w0 --repo acme/app'")
        assert "priv.role" in out, out

    with subtest("only orchestrators may become the worker"):
        box.fail("su agent -c 'sudo -n -u cylinder-worker id'")
        box.fail(f"{worker} 'sudo -n -u orch id'")
        out = box.succeed("su orch -c 'sudo -n -u cylinder-worker id -un'")
        assert out.strip() == "cylinder-worker", out

    with subtest("the orchestrator grants and the worker re-mints through sudo"):
        grant = json.loads(box.succeed("su orch -c 'cy --json grant w1 --repo acme/app'"))
        assert grant["state"] == "active", grant
        g = grant["grant"]
        box.succeed(f"{worker} 'test -r /run/cylinder/workspaces/{g}/lease'")
        box.fail(f"{worker} 'touch /run/cylinder/workspaces/{g}/bin/x'")
        box.fail(f"{worker} 'touch /run/cylinder/workspaces/{g}/env'")
        cred = box.succeed(
            f"{worker} 'printf \"protocol=http\\nhost=127.0.0.1:8080\\npath=acme/app.git\\n\" "
            f"| cy git-credential get --grant {g}'"
        )
        assert "password=ghs_vmtest" in cred, cred
        box.fail(f"{worker} 'sqlite3 /var/lib/cylinder/cylinder.db \"select 1\"'")
        box.fail(f"{worker} 'cat /var/lib/cylinder/tokens/*/acme.json'")

    with subtest("a job the orchestrator starts runs as the worker and cannot orchestrate"):
        other = json.loads(box.succeed("su orch -c 'cy --json grant w3 --repo acme/app'"))["grant"]
        g2 = json.loads(box.succeed("su orch -c 'cy --json grant w2 --repo acme/app'"))["grant"]
        out = box.succeed(
            f"su orch -c 'cd /tmp && ORCH_SECRET=s3cret cy run --grant {g2} --end-on-exit -- ${job} {other}'"
        )
        seen = dict(line.split("=", 1) for line in out.splitlines() if "=" in line)
        assert seen.get("user") == "cylinder-worker", out
        assert seen.get("home") == "/var/lib/cylinder-worker", out
        assert seen.get("gh") == f"/run/cylinder/workspaces/{g2}/bin/gh", out
        for op in ["grant", "list", "resume", "approve", "end-other"]:
            assert seen.get(op, "").startswith("refused"), (op, out)
            assert "priv.role" in seen[op], (op, out)
        assert seen.get("mint") == "ok", out
        assert seen.get("orch-home") == "closed", out
        assert seen.get("leak") == "none", out
        box.succeed(f"test ! -e /run/cylinder/workspaces/{g2}")
        shown = json.loads(box.succeed(f"su orch -c 'cy --json grant show {other}'"))
        assert shown["state"] == "active", shown
        out = box.fail(f"su agent -c 'cd /tmp && cy --json run --grant {other} -- true'")
        assert "run.worker" in out, out

    with subtest("doctor reports that jobs run as the worker"):
        _, out = box.execute("su orch -c 'cy --json doctor --offline'")
        doctor = json.loads(out)
        assert doctor["jobs"] == "worker-user", doctor
        assert doctor["worker"] == "cylinder-worker", doctor
        assert doctor["separation"] == "cylinder-user", doctor

    with subtest("ending the grant wipes the workspace"):
        box.succeed(f"su orch -c 'cy grant end {g}'")
        box.succeed(f"test ! -e /run/cylinder/workspaces/{g}")

    with subtest("the boot-time backstop ran as cylinder"):
        box.succeed("systemctl show -p Result cylinder-gc.service | grep -q success")
  '';
}
