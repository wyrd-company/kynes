# Test certificates

A certificate authority and a server certificate for `localhost` and `127.0.0.1`, valid for a hundred years, used only by the tests that check the OpenBao client trusts a configured CA file and refuses an untrusted certificate. The private key protects nothing. The CA's key was discarded after signing.

They were made with:

```sh
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout ca-key.pem -out ca.pem -days 36500 -subj "/CN=Kynes test CA" -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign"
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout server-key.pem -out server.csr -subj "/CN=localhost"
printf "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n" > ext.cnf
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca-key.pem -out server.pem -days 36500 -extfile ext.cnf
```
