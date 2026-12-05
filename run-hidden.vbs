' Twitch multiview - start node server.js with NO console window
Option Explicit
Dim fso, sh, dir, logf
Set fso = CreateObject("Scripting.FileSystemObject")
Set sh  = CreateObject("WScript.Shell")
dir = fso.GetParentFolderName(WScript.ScriptFullName)
logf = dir & "\server.log"
If fso.FileExists(logf) Then
  If fso.GetFile(logf).Size > 5242880 Then fso.DeleteFile logf
End If
sh.CurrentDirectory = dir
sh.Run "cmd /c node server.js >> """ & logf & """ 2>&1", 0, False
