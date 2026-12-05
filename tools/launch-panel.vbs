Option Explicit
' Double-click entry for Twitch multiview (run by wscript, started from Explorer).
'
' Why not the exe: Chromium's sandbox refuses to initialise anywhere inside
' TwitchMultiview.exe's process tree -- it dies in ~90 ms with 0x80000003, and the
' only way to get a window from there was --no-sandbox, which shows a warning bar.
' Started from Explorer -> wscript the sandbox is fine and no flag is needed.
'
' Server: reused when already running (open windows survive), started hidden otherwise.
Dim sh, fso, root, thorium, prof, args, i, up
Set sh  = CreateObject("WScript.Shell")
Set fso = CreateObject("Scripting.FileSystemObject")
root    = fso.GetParentFolderName(fso.GetParentFolderName(WScript.ScriptFullName))
thorium = sh.ExpandEnvironmentStrings("%LOCALAPPDATA%") & "\Thorium\Application\thorium.exe"
prof    = root & "\profile"

up = (HttpGet("http://127.0.0.1:8799/api/status") <> "")
Call Note("start: server up=" & up)
If Not up Then
  Call KillPort
  If fso.FileExists(root & "\run-hidden.vbs") Then
    sh.CurrentDirectory = root
    sh.Run "wscript.exe """ & root & "\run-hidden.vbs""", 0, False
  Else
    sh.CurrentDirectory = root
    sh.Run "cmd /c node server.js", 0, False
  End If
  For i = 1 To 40
    WScript.Sleep 500
    If HttpGet("http://127.0.0.1:8799/api/status") <> "" Then
      up = True
      Exit For
    End If
  Next
  Call Note("server up=" & up)
End If

If CountPanel() = 0 And fso.FileExists(thorium) Then
  args = "--app=http://127.0.0.1:8799/ --window-size=1500,950 --user-data-dir=""" & prof & """" & _
         " --autoplay-policy=no-user-gesture-required --disable-features=CalculateNativeWinOcclusion" & _
         " --no-first-run --no-default-browser-check"
  sh.Run """" & thorium & """ " & args, 1, False
  For i = 1 To 20
    WScript.Sleep 400
    If CountPanel() > 0 Then Exit For
  Next
  Call Note("panel launched, procs=" & CountPanel())
End If

If CountPanel() = 0 Then
  MsgBox "Browser did not start: " & thorium, 48, "Twitch"
End If

Sub KillPort()
  On Error Resume Next
  sh.Run "cmd /c """ & root & "\tools\kill-server.cmd""", 0, True
  On Error GoTo 0
End Sub

Sub Note(m)
  On Error Resume Next
  Dim f
  Set f = fso.OpenTextFile(root & "\launch.log", 8, True)
  f.WriteLine Now & "  " & m
  f.Close
  On Error GoTo 0
End Sub

' Only our own instance counts -- the everyday Thorium must not be mistaken for the panel.
Function CountPanel()
  Dim svc, list, p
  CountPanel = 0
  On Error Resume Next
  Set svc = GetObject("winmgmts:\\.\root\cimv2")
  Set list = svc.ExecQuery("select ProcessId,CommandLine from Win32_Process where Name='thorium.exe'")
  If Not list Is Nothing Then
    For Each p In list
      If InStr(1, p.CommandLine, "twitch-multiview", 1) > 0 Then CountPanel = CountPanel + 1
    Next
  End If
  On Error GoTo 0
End Function

Function HttpGet(u)
  Dim h
  HttpGet = ""
  On Error Resume Next
  Set h = CreateObject("WinHttp.WinHttpRequest.5.1")
  h.SetTimeouts 800, 800, 800, 800
  h.Open "GET", u, False
  h.Send
  If Err.Number = 0 And h.Status = 200 Then HttpGet = h.ResponseText
  On Error GoTo 0
End Function
