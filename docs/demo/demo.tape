# Records docs/user/assets/demo.gif. From the repository root, after
# `cargo build --bin kynes --example demo_token`, run `task demo`, which runs:
#
#   vhs docs/demo/demo.tape
#
# docs/demo/demo-env.sh signs the token with a throwaway key and stands in for
# the service's public endpoints.

Output docs/user/assets/demo.gif

Require bash
Require python3

Set Shell "bash"
Set FontSize 15
Set Width 1500
Set Height 640
Set Theme "Catppuccin Mocha"
Set Padding 24
Set Margin 12
Set MarginFill "#11111b"
Set BorderRadius 8
Set WindowBar "Colorful"
Set TypingSpeed 25ms

Hide
Type `source docs/demo/demo-env.sh && export PS1='lead> ' && clear` Enter
Sleep 2s
Show

Sleep 500ms
Type "export KYNES_TOKEN=$(cat token)" Enter
Sleep 500ms
Type "kynes verify" Enter
Sleep 6s

Type "clear" Enter
Type "helper_token=$(kynes attenuate --to t3-thread:helper --keep merge=wyrd-company/kynes --ttl 2h)" Enter
Sleep 2s

Hide
Type `export PS1='helper> ' T3CODE_THREAD_ID=helper KYNES_TOKEN=$helper_token && clear` Enter
Sleep 500ms
Show

Type "kynes verify --grant merge=wyrd-company/kynes --grant release=wyrd-company/kynes" Enter
Sleep 7s

Type "echo $?" Enter
Sleep 3s

Hide
Type "kynes_demo_down" Enter
Sleep 1s
