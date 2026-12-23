# NixOS VM test for K-3, K-3a and the worker user: with cylinder's module, the worker cannot read
# the App key or write cylinder's state, sudo runs `cy-priv` only without arguments, the worker
# cannot grant, and the orchestrator's grant lets the worker's credential helper mint a token
# through sudo. A job the orchestrator starts with `cy run` runs as the worker, keeps none of
# the orchestrator's environment, cannot call orchestrator operations and still mints through its
# lease; only orchestrators may run commands as the worker.
#
# Remote approvals: a second machine (`mac`) plays the owner's, with the owner key, the hub and an
# approver device with software keys. It enables the box over ssh; the device approves a grant and
# ends it, and the box learns of both from the timer of its sync user alone.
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
            if self.path in ("/repos/acme/app/installation", "/repos/acme/lib/installation") and self.app_jwt():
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
    try approve cy --json approve "$other" --reason "I need it"
    try deny cy --json deny "$other" --reason "not needed"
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

  # What a job says it needs `acme/lib` for: asks git's way for a token under its own grant.
  mintLib = pkgs.writeShellScript "mint-lib" ''
    printf 'protocol=http\nhost=127.0.0.1:8080\npath=acme/lib.git\n' \
      | cy git-credential get --grant "$CYLINDER_GRANT" | grep -q '^password=ghs_vmtest' \
      && echo mint=ok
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
          profiles.deployer.capabilities = [ "deploy:web#run" ];
          # Long enough for a take-back from the other machine, short enough for the test.
          grants.hold = "4s";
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
      # The owner's machine reaches the box over ssh as the orchestrator.
      services.openssh.enable = true;
      # Stands in for Tailscale Serve: the hub listens on its own machine's loopback only.
      systemd.services.hub-forward = {
        wantedBy = [ "multi-user.target" ];
        serviceConfig.ExecStart = "${pkgs.socat}/bin/socat TCP-LISTEN:7717,bind=127.0.0.1,fork,reuseaddr TCP:mac:7718";
      };
    };

  nodes.mac =
    { pkgs, ... }:
    {
      environment.systemPackages = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
      networking.firewall.allowedTCPPorts = [ 7718 ];
      systemd.services.hub-forward = {
        wantedBy = [ "multi-user.target" ];
        serviceConfig.ExecStart = "${pkgs.socat}/bin/socat TCP-LISTEN:7718,fork,reuseaddr TCP:127.0.0.1:7717";
      };
      programs.ssh.extraConfig = ''
        Host box
          User orch
          StrictHostKeyChecking accept-new
      '';
    };

  testScript = ''
    import json

    start_all()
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
        # A job may ask for more, but not without saying why.
        for op, code in {
            "grant": "grant.explanation_missing",
            "list": "priv.role",
            "resume": "priv.role",
            "approve": "priv.role",
            "deny": "priv.role",
            "end-other": "priv.lease",
        }.items():
            assert seen.get(op, "").startswith("refused"), (op, out)
            assert code in seen[op], (op, out)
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

    with subtest("the sync user may do nothing but sync, and does nothing without a roster"):
        sync = "su cylinder-sync -s /bin/sh -c"
        box.fail("id -nG cylinder-sync | grep -qw cylinder-agents")
        out = box.fail(f"{sync} 'cy --json grant list'")
        assert "priv.role" in out, out
        box.fail(f"{sync} 'sudo -n -u cylinder /bin/sh -c id'")
        box.fail(f"{sync} 'sudo -n -u cylinder-worker id'")
        out = box.fail(f"{sync} 'cy --json approvals sync'")
        assert "approval.off" in out, out
        box.succeed("systemctl is-active cylinder-sync.timer")

    with subtest("the owner's machine enables remote approvals on the box"):
        mac.wait_for_unit("multi-user.target")
        mac.succeed("install -d -m 0700 /root/.config/cylinder /root/.ssh /root/device")
        mac.succeed("echo 'box = \"mac\"' > /root/.config/cylinder/cylinder.toml")
        mac.succeed("echo 'correct horse battery staple' > /root/pass && chmod 0600 /root/pass")
        owner_key = json.loads(
            mac.succeed("cy --json secret owner-key init --passphrase-file /root/pass")
        )["owner_key"]
        # The module writes this from `ownerKey`; here the key exists only now.
        box.succeed(
            "sed 's/^\\[plugins.secrets-sops.config\\]$/&\\nowner_key = \"" + owner_key + "\"/' "
            "/etc/cylinder/cylinder.toml > /root/cylinder.toml"
        )
        box.succeed(f"grep -q {owner_key} /root/cylinder.toml")
        box.succeed("rm /etc/cylinder/cylinder.toml")
        box.succeed("install -m 0644 /root/cylinder.toml /etc/cylinder/cylinder.toml")
        mac.succeed("ssh-keygen -q -t ed25519 -N \"\" -f /root/.ssh/id_ed25519")
        public = mac.succeed("cat /root/.ssh/id_ed25519.pub").strip()
        box.succeed("install -d -m 0700 -o orch -g users /home/orch/.ssh")
        box.succeed(f"echo '{public}' > /home/orch/.ssh/authorized_keys")
        box.succeed("chown orch:users /home/orch/.ssh/authorized_keys")
        box.wait_for_unit("sshd.service")

        mac.succeed("systemd-run --unit cy-hub cy-hub serve --dir /var/lib/cy-hub")
        mac.wait_for_open_port(7717)
        mac.succeed(
            "cy approvals init --hub-url http://127.0.0.1:7717 --passphrase-file /root/pass"
        )
        report = json.loads(
            mac.succeed(
                "cy --json approvals enable-box devbox --ssh box --passphrase-file /root/pass"
            )
        )
        assert report["enforced"] is True, report
        assert report["note"] is None, report
        box.succeed(
            "test \"$(stat -c %U:%a /var/lib/cylinder/approval.key)\" = cylinder:600"
        )

    with subtest("a device is paired"):
        # `cy device pair` ends when its input closes. The driver talks through this shell's
        # terminal and nobody answers there, so cy must not ask for the device's words on it.
        mac.execute(
            "(sleep 120 | CYLINDER_NO_TTY=1 cy --json device pair --passphrase-file /root/pass > /root/pair.json)"
            " >/dev/null 2>&1 &"
        )
        mac.wait_until_succeeds("grep -q '\"step\":\"offer\"' /root/pair.json", timeout=60)
        link = json.loads(mac.succeed("head -n 1 /root/pair.json"))["link"]
        mac.succeed(f"cy-hub dev device --dir /root/device pair '{link}'")

    def by_timer(state, grant):
        # `cy grant show` exits 3 until the grant is issued, and the test shell sets pipefail.
        box.wait_until_succeeds(
            f"(su orch -c 'cy --json grant show {grant}' || true) | grep -q '\"state\":\"{state}\"'",
            timeout=150,
        )

    with subtest("a device approves a grant of the box, which the timer brings"):
        code, out = box.execute(
            "su orch -c 'cy --json grant w5 --profile deployer"
            " --what \"Deploy the fix\" --why \"The site is down\"'"
        )
        assert code == 3, out
        pending = json.loads(out)
        g5, request = pending["grant"], pending["request"]
        assert request.startswith("ar_"), pending
        # It reached the hub with the command that made it, signed with what the box saw.
        out = mac.succeed(f"cy-hub dev device --dir /root/device show {request}")
        assert "devbox" in out, out
        out = box.fail(f"{worker} 'cy --json deny {g5}'")
        assert "priv.role" in out, out

        # An answer that is taken back leaves the request as it was, on a box where a run of the
        # timer is all that talks to the hub.
        mac.succeed(f"cy-hub dev device --dir /root/device approve {request}")
        out = mac.succeed(f"cy-hub dev device --dir /root/device undo {request}")
        assert "applied" in out or "queued" in out, out
        box.succeed("systemctl start cylinder-sync.service")
        out = mac.succeed("cy-hub dev device --dir /root/device activity")
        assert "answer taken back" in out, out
        out = mac.succeed("cy-hub dev device --dir /root/device requests")
        assert f"{request} pending" in out, out
        box.succeed("sleep 5 && systemctl start cylinder-sync.service")
        code, out = box.execute(f"su orch -c 'cy --json grant show {g5}'")
        assert json.loads(out)["state"] == "pending", out

        # One that is not taken back counts after the hold, with nobody at the box.
        mac.succeed(f"cy-hub dev device --dir /root/device approve {request}")
        by_timer("approved", g5)
        issued = json.loads(box.succeed(f"su orch -c 'cy --json grant wait {g5}'"))
        assert issued["state"] == "active", issued
        assert issued["decided_by"] == "device", issued

    with subtest("a device ends that grant"):
        # The hub has to know the grant's box; the timer or the wait above told it.
        mac.succeed(f"cy-hub dev device --dir /root/device end devbox {g5}")
        by_timer("ended", g5)
        box.succeed(f"test ! -e /run/cylinder/workspaces/{g5}")
        box.succeed("systemctl show -p Result cylinder-sync.service | grep -q success")

    with subtest("a job asks with its lease, and only it learns the answer"):
        j1 = json.loads(box.succeed("su orch -c 'cy --json grant j1 --repo acme/app'"))["grant"]
        j2 = json.loads(box.succeed("su orch -c 'cy --json grant j2 --repo acme/app'"))["grant"]
        code, out = box.execute(
            f"{worker} 'CYLINDER_GRANT={j1} cy --json grant j1 --profile deployer"
            " --what \"Deploy the fix\" --why \"The site is down\"'"
        )
        assert code == 3, out
        asked = json.loads(out)
        child, request = asked["grant"], asked["request"]
        assert asked["requester"] == "job", asked
        out = box.fail(f"{worker} 'CYLINDER_GRANT={j2} cy --json grant show {child}'")
        assert "priv.lease" in out, out
        out = box.fail(f"{worker} 'CYLINDER_GRANT={j1} cy --json approve {child} --reason yes'")
        assert "priv.role" in out, out
        # The job carried its request to the hub itself.
        mac.succeed(f"cy-hub dev device --dir /root/device approve {request}")
        issued = json.loads(
            box.succeed(f"{worker} 'CYLINDER_GRANT={j1} cy --json grant wait {child}'")
        )
        assert issued["state"] == "active", issued
        assert issued["decided_by"] == "device", issued
        # It ends with the job's grant.
        box.succeed(f"su orch -c 'cy grant end {j1}'")
        box.succeed(f"test ! -e /run/cylinder/workspaces/{child}")
        box.succeed(f"su orch -c 'cy grant end {j2}'")

    with subtest("a device picks the scope of what a job asks for"):
        j3 = json.loads(box.succeed("su orch -c 'cy --json grant j3 --repo acme/app'"))["grant"]

        def ask_for_lib(command, scope):
            code, out = box.execute(
                f"{worker} 'CYLINDER_GRANT={j3} cy --json grant j3 --repo acme/lib"
                f" --what \"Push the fix\" --why \"The app needs it\"{command}'"
            )
            assert code == 3, out
            asked = json.loads(out)
            mac.succeed(
                "cy-hub dev device --dir /root/device approve"
                f" {asked['request']} --scope {scope}"
            )
            issued = json.loads(
                box.succeed(
                    f"{worker} 'CYLINDER_GRANT={j3} cy --json grant wait {asked['grant']}'"
                )
            )
            assert issued["state"] == "active", issued
            assert issued["scope"] == scope, issued
            return asked["grant"]

        # For one run: no token before it, the named command in it, no second run.
        once = ask_for_lib(" -- ${mintLib}", "once")
        out = box.fail(f"{worker} 'CYLINDER_GRANT={once} ${mintLib}' 2>&1")
        assert "grant.once.not_running" in out, out
        out = box.succeed(f"{worker} 'CYLINDER_GRANT={j3} cy run --grant {once}'")
        assert "mint=ok" in out, out
        box.succeed(f"test ! -e /run/cylinder/workspaces/{once}")
        box.fail(f"{worker} 'CYLINDER_GRANT={j3} cy run --grant {once}'")
        # The job's own lease does not reach the repository until the owner extends the job.
        box.fail(f"{worker} 'CYLINDER_GRANT={j3} ${mintLib}'")
        more = ask_for_lib("", "job")
        out = box.succeed(f"{worker} 'CYLINDER_GRANT={j3} ${mintLib}'")
        assert "mint=ok" in out, out
        box.succeed(f"su orch -c 'cy grant end {j3}'")
        box.succeed(f"test ! -e /run/cylinder/workspaces/{more}")

    with subtest("a hub that is away stops nothing"):
        mac.succeed("systemctl stop cy-hub.service")
        code, out = box.execute(
            "su orch -c 'cy --json grant w6 --profile deployer"
            " --what \"Deploy the fix\" --why \"The site is down\"'"
        )
        assert code == 3, out
        g6 = json.loads(out)["grant"]
        box.succeed("systemctl start cylinder-sync.service")
        box.fail("systemctl is-failed cylinder-sync.service")
        denied = json.loads(box.succeed(f"su orch -c 'cy --json deny {g6} --note \"not now\"'"))
        assert denied["state"] == "denied", denied

    with subtest("a sync that fails for another reason shows as a failed unit"):
        # No run of the timer in between, which could have read the key just before.
        box.succeed("systemctl stop cylinder-sync.timer cylinder-sync.service")
        box.succeed("mv /var/lib/cylinder/approval.key /root/approval.key")
        box.fail("systemctl start cylinder-sync.service")
        box.succeed("systemctl --failed --no-legend | grep -q cylinder-sync.service")
        box.succeed("mv /root/approval.key /var/lib/cylinder/approval.key")
        box.succeed("systemctl start cylinder-sync.service")
        box.fail("systemctl is-failed cylinder-sync.service")

    with subtest("the boot-time backstop ran as cylinder"):
        box.succeed("systemctl show -p Result cylinder-gc.service | grep -q success")
  '';
}
