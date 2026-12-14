title: Keep your films on a NAS
summary: Mount the NAS's share on the computer that runs Kinoteka, read-only, and give the mount point to the server.
---
Many people keep their films on a NAS (a Synology, say) and run Kinoteka on a small computer next to it. The computer mounts the share, and Kinoteka reads it like any other folder.

## 1. Share the folder from the NAS

Turn on NFS on the NAS and let the Kinoteka computer read the shared folder. On a Synology: **Control Panel → File Services → NFS**, tick *Enable NFS service*; then **Control Panel → Shared Folder**, pick the folder (`video`, say), **Edit → NFS Permissions → Create**, enter the Kinoteka computer's IP address and choose *Read only*.

## 2. Mount it on the Kinoteka computer

```sh
sudo apt install -y nfs-common
sudo mkdir -p /mnt/nas/video
echo '192.168.1.20:/volume1/video /mnt/nas/video nfs ro,soft,nofail,_netdev,x-systemd.automount 0 0' | sudo tee -a /etc/fstab
sudo systemctl daemon-reload && sudo mount -a
```

Use your NAS's address and the folder's path on it. `nofail` and `x-systemd.automount` let the computer start whether or not the NAS is up.

## 3. Give the mount point to Kinoteka

```sh
scripts/install.sh container --media /mnt/nas/video
```

Give it the mount point, not folders inside the share. The setup wizard then offers the folders in the share one by one (`Movies`, `TV Shows`…).

## When the NAS is away

A network share is not always there, and Kinoteka does not take that for deleted films:

- A library folder that is missing, empty or could not be read all the way through keeps everything the library knows about it: titles, artwork, edits, where you stopped watching. The library says which folder and why, and the next scan picks up where things are.
- Titles are removed only from folders a scan could read from top to bottom.
- The NAS's own housekeeping folders (`#snapshot`, `#recycle`, `@eaDir`) are skipped.

New files on a share are found by the regular scan (Settings sets how often), not instantly: a network share does not announce changes.
