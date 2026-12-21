# nginx in front of ChatTower

ChatTower speaks plain HTTP on `127.0.0.1:8181`. nginx in front of it adds
HTTPS. Browsers only allow the microphone and opening a local folder over HTTPS
or on `localhost`.

There are two ways to run it:

| Build | Who serves the page (HTML, JS, CSS) | Who serves `/api/` |
|---|---|---|
| `make embed` | the app itself, from inside the program | the app |
| `make build` | nginx, from `web/dist` | the app |

The first is simpler. The second lets nginx send the static files, compressed
and cached as you like, and you can update the page without restarting the
app.

The examples use `chat.example.com`, a certificate from Let's Encrypt, and the
app on its default address.

## What the app needs from the proxy

These hold for both builds:

- **No response buffering for `/api/` and `/v1/`.** Replies come word by word as server-sent
  events. With buffering, they arrive all at once at the end.
- **No request buffering, and a body size limit.** Files for a chat go straight
  through the app to the model and are never stored. With buffering, nginx
  writes them to its own disk first. The largest file the app accepts is 60 MB
  for audio and video, 20 MB for other files, and what the admin set for
  project files (20 MB by default).
- **`X-Forwarded-Proto` set by nginx**, never passed on from the browser. With
  `https`, the app marks its session cookie `Secure`.
- **HTTP/1.1 to the app, with `Content-Length`.** The app refuses chunked
  request bodies (411). nginx sends `Content-Length` when the browser does, and
  browsers always do for the app's requests.
- **One request per connection.** The app answers each request and closes the
  connection, so nginx opens a new one each time. On the same computer that costs
  almost nothing.
- **Long-lived connections are fine.** A reply can run for many minutes. The
  app sends a ping every 15 seconds, so nginx's default `proxy_read_timeout` of
  60 seconds never runs out.

## The common part

Name the app once as an `upstream`, in `/etc/nginx/conf.d/chattower-upstream.conf`
(any file that is included in the `http` block):

```nginx
upstream chattower {
    server 127.0.0.1:8181 max_fails=0;
}
```

All sites and locations then use `proxy_pass http://chattower;`, and moving the
app to another port or computer changes one line. `max_fails=0` keeps nginx
from marking the only server as down for 10 seconds after one failed request.
`keepalive` is left out on purpose: the app closes every connection after one
answer, so a pool of open connections would never fill.

Save this as `/etc/nginx/snippets/chattower-proxy.conf`:

```nginx
proxy_pass http://chattower;
proxy_http_version 1.1;
proxy_set_header Host $http_host;
proxy_set_header X-Forwarded-Proto $scheme;
proxy_set_header Connection "";
proxy_buffering off;
proxy_request_buffering off;
proxy_read_timeout 1h;
proxy_send_timeout 1h;
client_max_body_size 100m;
```

### Limits per address

Recommended. Behind nginx, every request comes to the app from
`127.0.0.1`, so the app can't tell one visitor from another. It limits
sign-in tries per account and how much runs at once, but only nginx can
slow down one address that guesses passwords, asks for many reset mails, or
keeps many connections open.

Save this as `/etc/nginx/conf.d/chattower-limits.conf` (it belongs in the
`http` block, like the upstream):

```nginx
# Sign-in, sign-up, password reset and SSO: 6 a minute per address, after the first 10.
limit_req_zone $binary_remote_addr zone=chattower_signin:10m rate=6r/m;
# Programs with a key: 10 a second per address, after the first 40.
limit_req_zone $binary_remote_addr zone=chattower_v1:10m rate=10r/s;
# Connections open at once, per address.
limit_conn_zone $binary_remote_addr zone=chattower_conn:10m;
limit_req_status 429;
limit_conn_status 429;
```

And this as `/etc/nginx/snippets/chattower-limited.conf`. The sites below
include it:

```nginx
location ~ ^/api/(setup|login|signup|forgot|reset|verify|second|passkey|sso)(/|$) {
    limit_req zone=chattower_signin burst=10 nodelay;
    limit_conn chattower_conn 4;
    error_page 429 = @chattower_slow;
    include snippets/chattower-proxy.conf;
}

# Other programs that use the API with a key. See api.md.
location /v1/ {
    limit_req zone=chattower_v1 burst=40 nodelay;
    limit_conn chattower_conn 8;
    error_page 429 = @chattower_slow_v1;
    include snippets/chattower-proxy.conf;
}

# The page shows this error in the user's language.
location @chattower_slow {
    default_type application/json;
    add_header Retry-After 60 always;
    return 429 '{"error":"too_many_requests"}';
}

# Programs read errors the way OpenAI writes them.
location @chattower_slow_v1 {
    default_type application/json;
    add_header Retry-After 5 always;
    return 429 '{"error":{"message":"Too many requests from this address.","type":"rate_limit_error"}}';
}
```

Only nginx's own limits get these answers. The app's 429 and 503 pass
through as they are.

Many people behind one address, as in an office, share these limits. Raise
`burst` if they get in each other's way. If another proxy or a CDN is in front
of nginx, `$binary_remote_addr` is that proxy: set nginx's `real_ip_header`
and `set_real_ip_from` for it first.

### From HTTP to HTTPS

And the redirect from HTTP, in the same site file as the server blocks below:

```nginx
server {
    listen 80;
    listen [::]:80;
    server_name chat.example.com;
    location /.well-known/acme-challenge/ { root /var/www/letsencrypt; }
    location / { return 301 https://$host$request_uri; }
}
```

## With `make embed`

The app serves everything, including its own security headers:

```nginx
server {
    listen 443 ssl;
    listen [::]:443 ssl;
    http2 on;
    server_name chat.example.com;

    ssl_certificate     /etc/letsencrypt/live/chat.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/chat.example.com/privkey.pem;
    add_header Strict-Transport-Security "max-age=31536000" always;

    include snippets/chattower-limited.conf;

    location / {
        include snippets/chattower-proxy.conf;
    }
}
```

That's all. The app already compresses its files and sends cache headers.

## With `make build`

`make build` makes two things:

- `./chattower`: the app, without the
  page. It answers only `/api/`, and `/v1/` for other programs.
- `web/dist`: the page. File names under `assets/` contain a hash of their
  content, so they can be cached forever. `index.html` must never be cached,
  because it names the current ones.

Copy them over, the page into a folder that nginx can read:

```sh
install -m 755 chattower /usr/local/bin/
rsync -a --delete web/dist/ /srv/chattower/web/
```

After an update, copy `web/dist` first and then restart the app. A browser that
still runs the old page loads the new one on its next visit.

### Security headers

Without the embedded page, nginx has to send the headers that the app would
send otherwise. They are in `src/assets.rs`, and they matter:

- The chat shows HTML, Markdown and SVG that models wrote.
- The page `preview.html` runs code that a model wrote.

Its headers lock that code in: it has no access to the app or the cookies,
and can't load anything from the network. Some browsers still let it send
data out by WebRTC, so the app tells people not to type passwords into a
preview.

Save this as `/etc/nginx/snippets/chattower-headers.conf`:

```nginx
add_header Strict-Transport-Security "max-age=31536000" always;
add_header X-Content-Type-Options "nosniff" always;
add_header Referrer-Policy "same-origin" always;
add_header Content-Security-Policy "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'" always;
```

And this as `/etc/nginx/snippets/chattower-preview-headers.conf`:

```nginx
add_header Strict-Transport-Security "max-age=31536000" always;
add_header X-Content-Type-Options "nosniff" always;
add_header Referrer-Policy "same-origin" always;
add_header Content-Security-Policy "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; webrtc 'block'; frame-ancestors 'self'" always;
add_header Cache-Control "no-cache" always;
```

nginx forgets the `add_header` lines of the `server` block in any `location`
that has its own. That's why every location below includes one of these
files.

### The site

```nginx
server {
    listen 443 ssl;
    listen [::]:443 ssl;
    http2 on;
    server_name chat.example.com;

    ssl_certificate     /etc/letsencrypt/live/chat.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/chat.example.com/privkey.pem;

    root /srv/chattower/web;

    gzip on;
    gzip_types text/css application/javascript image/svg+xml application/json;

    # Sign-in and /v1/, with their limits.
    include snippets/chattower-limited.conf;

    # The app.
    location /api/ {
        include snippets/chattower-proxy.conf;
    }

    # Files with a hash in their name never change.
    location /assets/ {
        include snippets/chattower-headers.conf;
        add_header Cache-Control "public, max-age=31536000, immutable" always;
        try_files $uri =404;
    }

    # Runs what models wrote, locked in.
    location = /preview.html {
        include snippets/chattower-preview-headers.conf;
    }

    # Shared chats: no search engines.
    location /share/ {
        include snippets/chattower-headers.conf;
        add_header X-Robots-Tag "noindex" always;
        add_header Cache-Control "no-cache" always;
        try_files $uri /index.html;
    }

    # Every other address is a page of the app.
    location / {
        include snippets/chattower-headers.conf;
        add_header Cache-Control "no-cache" always;
        try_files $uri /index.html;
    }
}
```

`try_files $uri /index.html` gives addresses like `/chats/12` to the page, which
shows the right chat. An address with a dot in its last part that doesn't
exist, such as `/missing.js`, also gets the page in this setup; the embedded
build answers 404 there.

## Checks

```sh
nginx -t && systemctl reload nginx
curl -sI https://chat.example.com/ | grep -i content-security
curl -sI https://chat.example.com/preview.html | grep -i sandbox
curl -s https://chat.example.com/api/status
for i in $(seq 12); do curl -s -o /dev/null -w '%{http_code} ' -H 'content-type: application/json' -d '{}' https://chat.example.com/api/login; done; echo
```

`/api/status` answers with JSON. If it answers with HTML, `/api/` doesn't
reach the app. The loop tries to sign in 12 times with nothing: the app answers
the first 11 with 400, and nginx the last one with 429. Wait a
minute after it before you sign in yourself.

To check that replies stream, write a long question in a chat. The words
should come one by one. If they all come at the end, something buffers:
nginx, or another proxy or CDN in front of it.

## Certificates

With certbot and the HTTP block above:

```sh
mkdir -p /var/www/letsencrypt
certbot certonly --webroot -w /var/www/letsencrypt -d chat.example.com
```

Add the `listen 443` block only once the certificate exists, or nginx won't
start.

## A sub-path

ChatTower expects to be at the root of its address, as `chat.example.com/`
and not `example.com/chat/`. Use a subdomain of its own.
