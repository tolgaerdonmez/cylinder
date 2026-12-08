# NixOS VM test for K-3 and K-3a: with cylinder's module, an agent user cannot read the App key
# or write cylinder's state, sudo runs `cy-priv` only without arguments, the agent cannot grant,
# and the orchestrator's grant lets the agent's credential helper mint a token through sudo.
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
        users = [
          "orch"
          "agent"
        ];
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

    with subtest("the agent cannot read root material or the state"):
        box.fail("su agent -c 'cat /var/lib/cylinder/root/app.json'")
        box.fail("su agent -c 'ls /var/lib/cylinder'")

    with subtest("sudo runs cy-priv only without arguments"):
        box.fail("su agent -c 'sudo -n -u cylinder /run/current-system/sw/bin/cy-priv --state-dir /tmp/x'")
        box.fail("su agent -c 'sudo -n -u cylinder /run/current-system/sw/bin/cy gc'")
        box.fail("su agent -c 'sudo -n -u cylinder /bin/sh -c id'")
        box.succeed("test ! -e /tmp/x")

    with subtest("the agent is no orchestrator"):
        out = box.fail("su agent -c 'cy --json grant w0 --repo acme/app'")
        assert "priv.role" in out, out

    with subtest("the orchestrator grants and the agent re-mints through sudo"):
        grant = json.loads(box.succeed("su orch -c 'cy --json grant w1 --repo acme/app'"))
        assert grant["state"] == "active", grant
        g = grant["grant"]
        box.succeed(f"su agent -c 'test -r /run/cylinder/workspaces/{g}/lease'")
        box.fail(f"su agent -c 'touch /run/cylinder/workspaces/{g}/bin/x'")
        box.fail(f"su agent -c 'touch /run/cylinder/workspaces/{g}/env'")
        cred = box.succeed(
            f"su agent -c 'printf \"protocol=http\\nhost=127.0.0.1:8080\\npath=acme/app.git\\n\" "
            f"| cy git-credential get --grant {g}'"
        )
        assert "password=ghs_vmtest" in cred, cred
        box.fail("su agent -c 'sqlite3 /var/lib/cylinder/cylinder.db \"select 1\"'")
        box.fail("su agent -c 'cat /var/lib/cylinder/tokens/*/acme.json'")

    with subtest("ending the grant wipes the workspace"):
        box.succeed(f"su orch -c 'cy grant end {g}'")
        box.succeed(f"test ! -e /run/cylinder/workspaces/{g}")

    with subtest("the boot-time backstop ran as cylinder"):
        box.succeed("systemctl show -p Result cylinder-gc.service | grep -q success")
  '';
}
