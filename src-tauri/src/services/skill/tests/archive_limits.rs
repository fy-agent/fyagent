use super::*;

/// 构造一个模拟 GitHub 归档的 ZIP：带一层 `repo-main/` 根目录，
/// 其中掺入用 `../` 逃逸的恶意条目。
///
/// 两个恶意条目走的是**不同**的拦截层，缺一不可：
/// - 两级 `../../`：净深度为负，`enclosed_name()` 自己就会拒绝；
/// - 一级 `../`：净深度非负，`enclosed_name()` **放行**且原样保留 `..`，
///   只有剥掉 root_name 之后的组件校验才能拦住。
fn build_zip_with_traversal_entry() -> Vec<u8> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default();

        // 合法条目：会被正常解压
        zip.start_file("repo-main/SKILL.md", opts).unwrap();
        zip.write_all(b"---\nname: ok\n---\n").unwrap();

        // 恶意条目 A：被 enclosed_name() 拒绝
        zip.start_file("repo-main/../../escaped.txt", opts).unwrap();
        zip.write_all(b"pwned").unwrap();

        // 恶意条目 B：能通过 enclosed_name()，靠组件校验拦截
        zip.start_file("repo-main/../escaped-one-level.txt", opts)
            .unwrap();
        zip.write_all(b"pwned").unwrap();

        zip.finish().unwrap();
    }
    buf
}

#[test]
fn copy_entry_within_budget_stops_before_exceeding_the_limit() {
    // 预算逐块累加，超限时中止且不再继续写——压缩炸弹声明的 size 不可信，
    // 所以判断只能基于实际读到的字节。
    let mut total = MAX_ARCHIVE_TOTAL_BYTES - 8;
    let mut reader = std::io::Cursor::new(vec![7u8; 64]);
    let mut writer: Vec<u8> = Vec::new();

    let err = SkillService::copy_entry_within_budget(&mut reader, &mut writer, &mut total)
        .expect_err("must reject once the budget is exhausted");
    assert!(
        err.to_string().contains("ARCHIVE_TOO_LARGE"),
        "unexpected error: {err}"
    );
    assert!(
        writer.is_empty(),
        "nothing may be written once the chunk would exceed the budget"
    );

    // 预算充足时照常写完
    let mut total = 0u64;
    let mut reader = std::io::Cursor::new(vec![7u8; 64]);
    let mut writer: Vec<u8> = Vec::new();
    SkillService::copy_entry_within_budget(&mut reader, &mut writer, &mut total)
        .expect("within budget");
    assert_eq!(writer.len(), 64);
    assert_eq!(total, 64);
}

#[test]
fn extract_repo_archive_rejects_too_many_entries() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default();
        for i in 0..(MAX_ARCHIVE_ENTRIES + 1) {
            zip.start_file(format!("repo-main/f{i}"), opts).unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
    }

    let temp = tempdir().expect("tempdir");
    let archive = zip::ZipArchive::new(std::io::Cursor::new(buf)).expect("archive parses");
    let err = SkillService::extract_repo_archive(archive, temp.path())
        .expect_err("entry count over the limit must be rejected");
    assert!(
        err.to_string().contains("ARCHIVE_TOO_MANY_ENTRIES"),
        "unexpected error: {err}"
    );
}

#[test]
fn extract_repo_archive_accepts_real_world_sized_skill_repos() {
    // #7475：hugohe3/ppt-master 整仓归档 13_248 条目，旧上限 10_000 把它当成
    // 压缩炸弹拒掉。下载的是整个仓库而非单个技能目录，上限必须容得下这种规模。
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    const ENTRIES: usize = 13_248;
    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default();
        zip.start_file("ppt-master-main/skills/ppt-master/SKILL.md", opts)
            .unwrap();
        zip.write_all(b"---\nname: ppt-master\n---\n").unwrap();
        for i in 1..ENTRIES {
            zip.start_file(
                format!("ppt-master-main/skills/ppt-master/templates/t{i}.md"),
                opts,
            )
            .unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
    }

    let temp = tempdir().expect("tempdir");
    let archive = zip::ZipArchive::new(std::io::Cursor::new(buf)).expect("archive parses");
    SkillService::extract_repo_archive(archive, temp.path())
        .expect("a 13k-entry skill repo must extract");
    assert!(temp.path().join("skills/ppt-master/SKILL.md").is_file());
    assert!(temp
        .path()
        .join(format!("skills/ppt-master/templates/t{}.md", ENTRIES - 1))
        .is_file());
}

#[test]
fn file_entries_are_charged_at_least_one_block() {
    // 空文件与小文件照样占 inode 和磁盘块。只按内容字节计费时，全是空文件的
    // 归档预算读数一直是 0，条目上限提高后就没有东西兜底了。
    let temp = tempdir().expect("tempdir");

    let mut total_bytes = 0u64;
    let mut empty = std::io::Cursor::new(Vec::<u8>::new());
    SkillService::write_file_within_budget(
        &mut empty,
        &temp.path().join("empty"),
        &mut total_bytes,
    )
    .expect("within budget");
    assert_eq!(total_bytes, FILE_ENTRY_BUDGET_COST);

    let mut small = std::io::Cursor::new(vec![7u8; 64]);
    SkillService::write_file_within_budget(
        &mut small,
        &temp.path().join("small"),
        &mut total_bytes,
    )
    .expect("within budget");
    assert_eq!(total_bytes, 2 * FILE_ENTRY_BUDGET_COST);

    // 超过一块的文件按实际字节计，不重复加最小值
    let mut large = std::io::Cursor::new(vec![7u8; FILE_ENTRY_BUDGET_COST as usize + 1]);
    SkillService::write_file_within_budget(
        &mut large,
        &temp.path().join("large"),
        &mut total_bytes,
    )
    .expect("within budget");
    assert_eq!(total_bytes, 3 * FILE_ENTRY_BUDGET_COST + 1);

    // 预算只差一个字节就满，再写一个 1 字节文件也必须被拦下
    let mut total_bytes = MAX_ARCHIVE_TOTAL_BYTES - FILE_ENTRY_BUDGET_COST + 1;
    let mut tiny = std::io::Cursor::new(vec![7u8; 1]);
    let err = SkillService::write_file_within_budget(
        &mut tiny,
        &temp.path().join("tiny"),
        &mut total_bytes,
    )
    .expect_err("a file that would exceed the block budget must be rejected");
    assert!(
        err.to_string().contains("ARCHIVE_TOO_LARGE"),
        "unexpected error: {err}"
    );
}

#[test]
fn extract_repo_archive_rejects_path_traversal_entries() {
    let temp = tempdir().expect("tempdir");
    // dest 放在深一层，这样逃逸一层/两层都落在 temp 内、可被检出
    let dest = temp.path().join("nested").join("dest");
    fs::create_dir_all(&dest).expect("create dest");

    let bytes = build_zip_with_traversal_entry();
    let archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("archive parses");

    SkillService::extract_repo_archive(archive, &dest).expect("extract must not fail");

    // 合法条目正常落盘
    assert!(
        dest.join("SKILL.md").is_file(),
        "legitimate entry should be extracted"
    );
    // 两级逃逸：不得写到 dest 之外
    assert!(
        !temp.path().join("escaped.txt").exists(),
        "zip-slip entry must not escape dest (temp root)"
    );
    assert!(
        !temp.path().join("nested").join("escaped.txt").exists(),
        "zip-slip entry must not escape dest (parent dir)"
    );
    // 一级逃逸：enclosed_name() 放行的那一类，必须被组件校验拦住
    assert!(
        !temp
            .path()
            .join("nested")
            .join("escaped-one-level.txt")
            .exists(),
        "single-`..` entry must not escape dest (enclosed_name allows it)"
    );
}

#[test]
fn extract_repo_archive_skips_a_symlink_that_contains_itself() {
    // `dir/link -> ..` 解析后正是归档根：它**通过**「目标必须在 base 内」的
    // 检查，因为目标就是 base 本身。没有第二道自包含检查时，
    // copy_dir_recursive(base, base/dir/link) 会把根复制进自己的子目录，
    // 每递归一层都重新看到刚落盘的副本，直到 PATH_MAX 才以 IO 错误收场。
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default();
        zip.start_file("repo-main/SKILL.md", opts).unwrap();
        zip.write_all(b"---\nname: t\ndescription: d\n---\n")
            .unwrap();
        zip.add_directory("repo-main/dir/", opts).unwrap();
        zip.add_symlink("repo-main/dir/link", "..", opts).unwrap();
        zip.finish().unwrap();
    }

    let temp = tempdir().expect("tempdir");
    let dest = temp.path().join("dest");
    fs::create_dir_all(&dest).expect("create dest");
    let archive = zip::ZipArchive::new(std::io::Cursor::new(buf)).expect("archive parses");

    SkillService::extract_repo_archive(archive, &dest)
        .expect("a self-containing symlink must be skipped, not blow up the extraction");

    assert!(
        dest.join("SKILL.md").is_file(),
        "legitimate entries must still be extracted"
    );
    assert!(
        !dest.join("dir").join("link").exists(),
        "a symlink whose target contains the link itself must not be materialized"
    );
}

#[test]
fn symlink_materialization_is_charged_to_the_archive_budget() {
    // symlink 的物化走第二遍、与解压循环不同的代码路径。若它不计入同一个
    // 预算，「一个大文件 + N 个指向它的 symlink」就能写下 N 倍字节而上限
    // 全程显示合规。这里把预算预置到接近上限来验证物化确实在计费。
    let temp = tempdir().expect("tempdir");
    let base = temp.path().join("base");
    fs::create_dir_all(base.join("payload")).expect("create payload dir");
    fs::write(base.join("payload").join("big.bin"), vec![b'x'; 4096]).expect("write payload");

    let symlinks = vec![(base.join("copy"), "payload".to_string())];
    let mut total_bytes = MAX_ARCHIVE_TOTAL_BYTES - 1024;

    let err = SkillService::resolve_symlinks_in_dir(&base, &symlinks, &mut total_bytes)
        .expect_err("materializing 4 KiB with 1 KiB of budget left must fail");
    assert!(
        err.to_string().contains("ARCHIVE_TOO_LARGE"),
        "unexpected error: {err}"
    );
}

#[test]
fn symlink_guard_sees_through_unnormalized_link_paths() {
    // `enclosed_name()` 不消解 `..`，所以 link_path 可能长成 `e/../d/self`。
    // 守卫若拿它按字面跟规范化过的目标比组件，会在第一段（`e` vs `d`）就判定
    // "不包含"——而这个位置物理上就在 `d` 里面，把 `d` 复制进去正是递归自复制。
    let temp = tempdir().expect("tempdir");
    let base = temp.path().join("base");
    fs::create_dir_all(base.join("d").join("sub")).expect("create d");
    fs::create_dir_all(base.join("e")).expect("create e");

    let link_path = base.join("e").join("..").join("d").join("self");
    let symlinks = vec![(link_path, ".".to_string())];
    let mut total_bytes = 0u64;

    SkillService::resolve_symlinks_in_dir(&base, &symlinks, &mut total_bytes)
        .expect("a self-containing symlink must be skipped, not blow up the extraction");

    assert!(
        !base.join("d").join("self").exists(),
        "a link that physically lives inside its own target must not be materialized"
    );
}

/// 记录实际被消耗了多少字节的 reader。
///
/// 直接断言返回值是不够的：函数末尾本就有一道长度检查，把 `take` 的上限拆掉
/// 之后它照样返回 `None`，断言仍然通过——而炸弹的危害全在读取过程里，不在
/// 返回值。只有观测消耗量才能真正钉住"读取是有界的"。
struct CountingReader {
    remaining: u64,
    consumed: u64,
}

impl std::io::Read for CountingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 {
            return Ok(0);
        }
        let n = buf.len().min(self.remaining as usize);
        buf[..n].fill(b'a');
        self.remaining -= n as u64;
        self.consumed += n as u64;
        Ok(n)
    }
}

#[test]
fn read_symlink_target_is_bounded_and_charged() {
    // 一个打着 symlink 标志、解压流却极大的条目：zip 2.4.2 的 make_reader
    // 不按声明的 uncompressed_size 截断，没有上限就会被整条读进内存。
    let mut oversized = CountingReader {
        remaining: 8 * 1024 * 1024,
        consumed: 0,
    };
    let mut total_bytes = 0u64;

    let target = SkillService::read_symlink_target(&mut oversized, &mut total_bytes)
        .expect("an oversized target must be skipped, not raise");
    assert!(
        target.is_none(),
        "a target longer than a path can plausibly be must be rejected"
    );
    assert_eq!(total_bytes, 0, "a rejected target must not be charged");
    assert!(
        oversized.consumed <= MAX_SYMLINK_TARGET_BYTES + 1,
        "the read must stop at the cap instead of draining the stream, consumed {}",
        oversized.consumed
    );

    // 正常目标照常读出来并计费
    let mut normal = std::io::Cursor::new(b"../shared".to_vec());
    let target = SkillService::read_symlink_target(&mut normal, &mut total_bytes)
        .expect("a normal target must be read");
    assert_eq!(target.as_deref(), Some("../shared"));
    assert_eq!(total_bytes, 9);
}

#[test]
fn directory_materialization_is_charged_to_the_archive_budget() {
    // 全是空目录的归档一个内容字节都不写。不给目录计费，第二遍的 symlink
    // 解析就能让目录数按层数指数增长，而预算读数一直停在 0。
    let temp = tempdir().expect("tempdir");
    let src = temp.path().join("src");
    fs::create_dir_all(src.join("a").join("b")).expect("create tree");

    let mut total_bytes = MAX_ARCHIVE_TOTAL_BYTES - DIRECTORY_BUDGET_COST;
    let err =
        SkillService::copy_dir_within_budget(&src, &temp.path().join("dest"), &mut total_bytes)
            .expect_err("materializing directories past the limit must fail");
    assert!(
        err.to_string().contains("ARCHIVE_TOO_LARGE"),
        "unexpected error: {err}"
    );
}

#[test]
fn create_dir_all_charges_every_directory_it_creates() {
    // `create_dir_all` 一次能把缺失的父目录全建出来，所以一个条目名
    // `a/a/…/a/f.txt` 可以隐式造出几百层。按调用次数计费会严重低估。
    let temp = tempdir().expect("tempdir");
    let deep = temp.path().join("a").join("b").join("c");

    // 预算只够两层，建三层必须被拦下
    let mut total_bytes = MAX_ARCHIVE_TOTAL_BYTES - 2 * DIRECTORY_BUDGET_COST;
    let err = SkillService::create_dir_all_within_budget(&deep, &mut total_bytes)
        .expect_err("creating more directories than the budget allows must fail");
    assert!(
        err.to_string().contains("ARCHIVE_TOO_LARGE"),
        "unexpected error: {err}"
    );
    assert!(
        !deep.exists(),
        "nothing must be created once the budget is exceeded"
    );
}

#[test]
fn extract_local_zip_leaves_no_partial_directory_when_it_fails() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    // scratch 只喂给这一次解压：并发测试的临时目录不会落进来，
    // 所以"必须为空"的断言观测到的恰好就是这次解压的残留
    let holder = tempdir().expect("tempdir");
    let scratch = tempdir().expect("tempdir");

    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default();
        // `x` 先落成文件，再要求把它当目录用 —— create_dir_all 必然失败，
        // 而这个失败发生在临时目录已经建好、且已经写进去东西之后
        zip.start_file("x", opts).unwrap();
        zip.write_all(b"i am a file").unwrap();
        zip.start_file("x/y", opts).unwrap();
        zip.write_all(b"and my parent is not a directory").unwrap();
        zip.finish().unwrap();
    }
    let zip_path = holder.path().join("collide.zip");
    fs::write(&zip_path, &buf).expect("write zip");

    let result = SkillService::extract_local_zip_in(&zip_path, scratch.path());

    assert!(
        result.is_err(),
        "the fixture must actually fail after the temp dir exists"
    );
    let leftovers: Vec<_> = fs::read_dir(scratch.path())
        .expect("read scratch")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    assert!(
        leftovers.is_empty(),
        "a failed extraction must not leave a partial directory behind: {leftovers:?}"
    );
}

#[test]
fn extract_local_zip_hands_back_a_guard_that_owns_the_tree() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    // 解压成功之后调用方还要走扫描 / 取 SSOT / 复制 / 写库 / 同步一长串 `?`。
    // 之前返回裸 PathBuf，清理靠每条出口手写 remove_dir_all——实测漏了不止一条
    // （install_from_zip 的 copy_dir_recursive 与 save_skill、update_skill 的
    // copy_dir_recursive、fetch_repo_skills 的 scan_dir_recursive 都会漏）。
    let holder = tempdir().expect("tempdir");
    let scratch = tempdir().expect("tempdir");

    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default();
        zip.start_file("s/SKILL.md", opts).unwrap();
        zip.write_all(b"# skill").unwrap();
        zip.finish().unwrap();
    }
    let zip_path = holder.path().join("ok.zip");
    fs::write(&zip_path, &buf).expect("write zip");

    let extracted = SkillService::extract_local_zip_in(&zip_path, scratch.path())
        .expect("extract must succeed");
    assert!(
        extracted.path().join("s").join("SKILL.md").exists(),
        "the fixture must actually extract something worth cleaning up"
    );

    // 模拟调用方在下游任意一个 `?` 上提前返回
    drop(extracted);

    let leftovers: Vec<_> = fs::read_dir(scratch.path())
        .expect("read scratch")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    assert!(
        leftovers.is_empty(),
        "dropping the extraction result must take the whole tree with it: {leftovers:?}"
    );
}

#[test]
#[serial_test::serial]
fn extract_local_zip_rejects_dot_dot_entries() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default();
        zip.add_directory("d/", opts).unwrap();
        zip.add_directory("e/", opts).unwrap();
        // 净深度非负，enclosed_name() 放行；未消解的 `..` 会把它落到 d 里面
        zip.start_file("e/../d/leaked.txt", opts).unwrap();
        zip.write_all(b"x").unwrap();
        zip.finish().unwrap();
    }

    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let zip_path = temp.path().join("dots.zip");
    fs::write(&zip_path, &buf).expect("write zip");

    let extracted = SkillService::extract_local_zip(&zip_path).expect("extract must not fail");
    assert!(
        !extracted.path().join("d").join("leaked.txt").exists(),
        "an entry with an unresolved `..` must be skipped, not silently relocated"
    );
}

#[test]
#[serial_test::serial]
fn extract_local_zip_rejects_too_many_entries() {
    // 本地 ZIP 走的是另一个解压器，条目上限曾只加在远端归档那条路径上。
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default();
        for i in 0..(MAX_ARCHIVE_ENTRIES + 1) {
            zip.start_file(format!("f{i}"), opts).unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
    }

    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let zip_path = temp.path().join("bomb.zip");
    fs::write(&zip_path, &buf).expect("write zip");

    let err = SkillService::extract_local_zip(&zip_path)
        .expect_err("entry count over the limit must be rejected for local ZIPs too");
    assert!(
        err.to_string().contains("ARCHIVE_TOO_MANY_ENTRIES"),
        "unexpected error: {err}"
    );
}
