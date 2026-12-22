# ApiFire 0.1.0 发布包

本压缩包同时包含可直接安装的插件包和完整插件源码。

## 直接安装

在 OpenIDEA 中打开插件管理，执行“从磁盘安装插件”，选择：

`dist/iyim.apifire-0.1.0.oiplugin`

安装后按提示确认插件权限并重启 IDE。

## 源码结构

- `src/`：Rust 插件后端源码
- `web-src/`：Vue 3 前端源码
- `web/`：已构建的前端资源
- `dist/plugin.wasm`：已编译的插件后端
- `icons/`：插件图标与源码行内箭头图标
- `plugin.toml`：插件清单
- `Cargo.toml` / `Cargo.lock`：Rust 依赖
- `README.md` / `DESIGN.md`：功能说明与设计文档

压缩包不包含 `target/` 和 `web-src/node_modules/`。

## 重新构建

```powershell
# 前端
cd web-src
npm ci
npm run build

# 插件
cd ..
openidea-plugin build .
openidea-plugin pack . --key iyim.key --publisher iyim --out dist/iyim.apifire-0.1.0.oiplugin
openidea-plugin check dist/iyim.apifire-0.1.0.oiplugin
```
