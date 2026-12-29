# SSH keys for the tests

A certificate authority, and a key of every accepted type with a user certificate from it for the principal `tools`, all made with OpenSSH. Each `.sig` is what `ssh-keygen -Y sign` made of the seven lines in the `.message` file beside it, so the tests hold Kynes to OpenSSH's own signatures. `encrypted` is a key with the passphrase `passphrase`.

The keys are public, so trust none of them anywhere. The certificates never expire. `./make.sh` makes all of it again in this folder, with new keys.
