# Install on a VPS

For a rented server such as one from Contabo, Hetzner or DigitalOcean. One command does the work; count on 20 to 40 minutes, most of it waiting.

## What you need

- **Ubuntu 24.04 or newer, x86_64.** At Contabo, choose the Ubuntu 24.04 image without a control panel.
- **8 GB of memory and 4 cores** or more. 4 GB is enough for chat and little browser work.
- **30 GB of free disk**, more if bots make videos.
- **A domain or subdomain**, such as `bots.example.com`. At your domain's DNS, add an **A** record from it to the server's IP address first. Without a domain see [below](#without-a-domain).

## Install

Sign in to the server as root (`ssh root@<server-ip>`), then:

```sh
curl -fsSL https://raw.githubusercontent.com/Tekxora/zevbot/main/deploy/install-server.sh -o install-server.sh
bash install-server.sh bots.example.com
```

It makes a user `zevbot`, installs the bots' computer and the AI programs, builds ZevBot, starts it as the service `zevbot`, and gets https through Caddy. At the end it shows the address and where your first password is.

Open the address, sign in, and scan the code with an authenticator app. Then change the password in **Settings → Account & security**.

## Connect an AI account

Open **Settings → AI connections**. The programs are already installed; you sign in from the browser and need no terminal.

| | How |
| --- | --- |
| **Claude** (Pro or Max) | **Connect**, open the link, allow, paste the code back |
| **Codex** (ChatGPT plan) | **Connect**, open the link, type the code shown |
| **Google Antigravity** | **Connect**, open the link, sign in to Google, paste the code back |
| **API key** | **Add API**, for any OpenAI-compatible provider |

ZevBot runs each maker's own program and signs in through it. Follow the terms of your plan: an account is for you, not for sharing.

If one says "CLI is not installed", run the install command again. If Antigravity asks to sign in again and again, see [Backend](backend.md#google-antigravity).

## Faster videos with your own Colab GPU

A VPS has no graphics card, so long videos render slowly on it. With Google Colab, bots send them to a GPU and bring the files back: [Using ZevBot](using-zevbot.md#8-video-rendering-on-google-colab).

## Beside other websites

When a web server already runs on the machine, the script changes nothing in it. Add ZevBot's domain there yourself. For nginx, inside your `server` block with https:

```nginx
location ~ ^/screen/(69[0-9][0-9])/(.*)$ {
    auth_request /_owner_check;
    proxy_pass http://127.0.0.1:$1/$2$is_args$args;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_buffering off;
    proxy_read_timeout 3600;
}
location = /_owner_check {
    internal;
    proxy_pass http://127.0.0.1:3000/api/auth/check;
    proxy_pass_request_body off;
    proxy_set_header Content-Length "";
    proxy_set_header Cookie $http_cookie;
}
location / {
    proxy_pass http://127.0.0.1:3000;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $http_host;
    proxy_set_header X-Real-IP $remote_addr;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_buffering off;
    proxy_request_buffering off;
    proxy_read_timeout 900;
    client_max_body_size 0;
}
```

If port 3000 is taken, set another `PORT` in `/home/zevbot/zevbot/.env`, restart ZevBot and use that number here.

## Without a domain

Run the script without one. ZevBot then answers only on the server itself, and you reach it through SSH:

```sh
ssh -N -L 3000:127.0.0.1:3000 root@<server-ip>
```

Open `http://127.0.0.1:3000`. The username is `owner`. Connecting Google, Meta and other accounts needs a domain. Run the script again with one when you have it; everything stays.

## Good to know

| | |
| --- | --- |
| Settings | `/home/zevbot/zevbot/.env`, then `systemctl restart zevbot` |
| Log | `journalctl -u zevbot -f` |
| Your data | `/home/zevbot/data` and `/home/zevbot/workspace`: back these up |
| Update | **Update available** in the profile menu, or run the script again |
| Bots that administer the server | Off. See [Configuration](configuration.md#server-administration) |

Open ports 80 and 443 if a firewall is on: `ufw allow 80,443/tcp`.
