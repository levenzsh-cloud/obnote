# .base 日历视图

`.base` 新增 `type: calendar` 视图（与表格/看板/卡片并列，
视图切换器四种齐全），复用宿主 Calendar 组件渲染筛选后的行：
月/周/日、多日条、拖拽改期与一方日历插件同一套交互。

```yaml
views:
  - type: calendar
    name: 日历
    dateField: due        # 必填语义；缺省自动探测 due/date/start/deadline
    endField: end         # 可选；缺省探测 end/dueEnd/endDate（行集有才启用）
    titleField: name2     # 可选；缺省笔记标题
    colorField: status    # 可选；#rrggbb 原样，状态词映射，其他文本哈希调色
    mode: month           # month/week/day，UI 切换后保守写回本行
```

字段可为属性名或 `formula.<名>`。`dateField` 为公式列时只读展示
（条目不可拖、不能双击新建，界面有提示）；普通属性可写回。

## 交互

- 点条目打开笔记，Cmd/Ctrl 点击新 Tab。
- 双击空白日（月视图格 / 周日视图小时列）新建笔记：落点为
  filters 里 `file.inFolder("…")` 的文件夹（无则 `.base` 所在
  文件夹），自动带 `dateField: 该日` 属性，进入重命名。
- 拖拽改期：月视图拖到日、周/日视图拖到小时轴（30 分钟吸附），
  写回 `dateField`/`endField` 并保时长；原无 `end` 且仍单日时
  不凭空创建 `end` 属性。改期后顶部出现撤销条，一键恢复
  （含删除拖拽新建的 `end`）。
- 无日期行（缺失/非法日期）进右侧「无日期」列表：拖到日历
  排期，或点选后点目标日（Esc 取消）；撤销恢复原原始值。
- `end` 早于 `date` 时按单日条目显示，不报错。
- 笔记里 `![[x.base]]` 嵌入时，首视图为 calendar/cards/board
  则按该视图渲染（不再一律表格）。

## 写回与兼容

- 视图配置（`mode`）写回 `.base` 时只改该视图的 `mode` 行，
  注释、未知键、格式原样保留；文件中视图条目数与解析数
  不一致（含未知 type 视图）时跳过持久化、只记会话状态，
  避免写错视图。
- 未知顶层键与未知视图键在解析/序列化（列宽保存等整文件
  写回）时原样保留，不破坏 Obsidian/未来版本扩展字段。
- 日期为本地墙钟 `YYYY-MM-DD[THH:mm]`，不做时区转换；
  「今天」按 UTC 日计算（与公式 `today()` 一致）。

示例：`sample-vault/项目/项目数据库.base` 日历视图
（`due`/`end`/`status`），项目笔记带多日跨度，
无 `due` 的项目进无日期列表。
