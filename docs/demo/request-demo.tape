# Records docs/user/assets/request-demo.gif. From the repository root, run
# `task demo:request`, which builds `kynes` and runs:
#
#   vhs docs/demo/request-demo.tape

Output docs/user/assets/request-demo.gif

Require bash
Require python3

Set Shell "bash"
Set FontSize 15
Set Width 1400
Set Height 740
Set Theme "Catppuccin Mocha"
Set Padding 24
Set Margin 12
Set MarginFill "#11111b"
Set BorderRadius 8
Set WindowBar "Colorful"
Set TypingSpeed 20ms

Hide
Type `source docs/demo/request-demo-env.sh && export PS1='lead> ' && clear` Enter
Sleep 1s
Show

Sleep 500ms
Type "kynes request --label 'Kynes release night' --operator-choice-delegable --delegable-grant merge=wyrd-company/kynes --grant release=wyrd-company/kynes --directive 'Do not merge until CI is green' --ttl 24h" Enter
Sleep 4s

Type "kynes collect $id --wait" Enter
Sleep 7s

Type "kynes verify --token-file $XDG_STATE_HOME/kynes/requests/$id/token" Enter
Sleep 7s

Hide
Type "kynes_request_demo_down" Enter
Sleep 500ms
