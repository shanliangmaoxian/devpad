# TODO

## SSH 密码改用系统钥匙串（待办）

当前 SSH 服务器密码以 AES-256-GCM 加密保存在应用配置目录的 `secrets.json`，密钥 `secrets.key` 放在同目录、权限均为 `0600`。
按个人/局域网使用场景已经够用，但密钥与密文同机存放，防不住以当前用户身份运行的恶意进程。
以后如需更强的本地保护，再切回系统凭据存储：

- **目标**：macOS Keychain / Windows Credential Manager / Linux Secret Service，密码不再明文落盘。
- **实现要点**：
  - 保持 `SecretStore` 的调用接口（`load` / `get` / `set` / `remove` / `save`）不变，只替换存储后端。
  - macOS 上未签名的开发构建每次编译 cdhash 都会变化，直接访问钥匙串会反复弹授权框甚至被拒绝；
    可先用系统 `/usr/bin/security` 命令代存（不弹窗），正式发布时配置稳定签名后再直接用 `keyring` crate。
  - 非 macOS 平台直接用 `keyring`（Windows Credential Manager / Linux Secret Service）。
  - 提供一次性迁移：首次启动时把 `secrets.json` 中的条目解密导入钥匙串，确认成功后删除 `secrets.json` 与 `secrets.key`。
  - 钥匙串不可用（被锁定、无 Secret Service 等）时回退为终端交互输入，不要阻塞连接。
- **验收**：保存密码后 `secrets.json` 不再包含明文；重启应用后双击连接可免密登录；取消/清除密码后钥匙串条目被删除。
