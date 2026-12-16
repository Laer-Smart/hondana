# Sign-in behind a reverse proxy

`HONDANA_PASSWORD` asks for a password on every request. If a proxy signs people in instead,
for example to keep them signed in with a cookie, hondana can limit password guessing for it:
`GET /gate` answers 204 while a try is allowed and 429 after 20 tries from one address, or 200
from everyone, within 15 minutes. The address is read from `Cf-Connecting-Ip`, so this expects
a Cloudflare tunnel in front; without that header everyone shares one count.

With Caddy, ask only about requests that carry a password, and keep the order with `route`,
because Caddy otherwise checks the password before it asks:

```
@signed_in header_regexp Cookie (^|;\s*)session=A_LONG_RANDOM_VALUE(;|$)
handle @signed_in {
	reverse_proxy 127.0.0.1:4600 {
		header_up Host 127.0.0.1
	}
}
handle {
	route {
		@password header Authorization *
		forward_auth @password 127.0.0.1:4600 {
			uri /gate
			header_up Host 127.0.0.1
		}
		basic_auth {
			you PASSWORD_HASH
		}
		header >Set-Cookie "session=A_LONG_RANDOM_VALUE; Path=/; HttpOnly; Secure; SameSite=Lax"
		reverse_proxy 127.0.0.1:4600 {
			header_up Host 127.0.0.1
		}
	}
}
```

People who are already signed in are not affected by the limit.
