use super::*;
use merman_model::OperationControlResult;
use merman_model::text::is_ecmascript_whitespace;

#[derive(Debug, Clone)]
pub(super) enum StartTimeRaw {
    PrevTaskEnd,
    GetStartDate { start_data: String },
}

#[derive(Debug, Clone)]
pub(super) struct RawTaskRaw {
    pub(super) data: String,
    pub(super) start_time: StartTimeRaw,
    pub(super) end_data: String,
}

#[derive(Debug, Clone)]
pub(super) struct RawTask {
    pub(super) section: String,
    pub(super) section_index: Option<usize>,
    pub(super) type_: String,
    pub(super) processed: bool,
    pub(super) manual_end_time: bool,
    pub(super) render_end_time: Option<OffsetDateTime>,
    pub(super) raw: RawTaskRaw,
    pub(super) task: String,
    pub(super) classes: Vec<String>,
    pub(super) id: String,
    pub(super) prev_task_id: Option<String>,
    pub(super) active: bool,
    pub(super) done: bool,
    pub(super) crit: bool,
    pub(super) milestone: bool,
    pub(super) vert: bool,
    pub(super) order: i64,
    pub(super) start_time: Option<OffsetDateTime>,
    pub(super) end_time: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct GanttDb {
    pub(super) acc_title: String,
    pub(super) acc_descr: String,
    pub(super) diagram_title: String,

    pub(super) date_format: String,
    pub(super) axis_format: String,
    pub(super) tick_interval: Option<String>,
    pub(super) today_marker: String,
    pub(super) includes: Vec<String>,
    pub(super) excludes: Vec<String>,
    include_keys: HashSet<String>,
    exclude_keys: HashSet<String>,
    pub(super) links: HashMap<String, String>,
    pub(super) click_events: HashMap<String, GanttClickEvent>,

    pub(super) sections: Vec<String>,
    pub(super) current_section: String,
    pub(super) current_section_index: Option<usize>,
    #[cfg(feature = "presentation")]
    pub(super) display_mode: String,

    pub(super) inclusive_end_dates: bool,
    pub(super) top_axis: bool,
    pub(super) weekday: String,
    pub(super) weekend: String,

    pub(super) raw_tasks: Vec<RawTask>,
    pub(super) task_index: HashMap<String, usize>,
    pub(super) task_cnt: i64,
    pub(super) last_task_id: Option<String>,
    pub(super) last_order: i64,

    pub(super) security_level: String,
}

impl GanttDb {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
        self.weekday = "sunday".to_string();
        self.weekend = "saturday".to_string();
    }

    pub(super) fn set_security_level(&mut self, level: Option<&str>) {
        self.security_level = level.unwrap_or("strict").to_string();
    }

    pub(super) fn set_date_format(&mut self, txt: &str) {
        self.date_format = txt.to_string();
    }

    pub(super) fn enable_inclusive_end_dates(&mut self) {
        self.inclusive_end_dates = true;
    }

    pub(super) fn enable_top_axis(&mut self) {
        self.top_axis = true;
    }

    pub(super) fn set_axis_format(&mut self, txt: &str) {
        self.axis_format = txt.to_string();
    }

    pub(super) fn set_tick_interval(&mut self, txt: &str) {
        self.tick_interval = Some(txt.to_string());
    }

    pub(super) fn set_today_marker(&mut self, txt: &str) {
        self.today_marker = txt.to_string();
    }

    pub(super) fn set_includes(
        &mut self,
        txt: &str,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        merge_list_lower(&mut self.includes, &mut self.include_keys, txt, control)
    }

    pub(super) fn set_excludes(
        &mut self,
        txt: &str,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        merge_list_lower(&mut self.excludes, &mut self.exclude_keys, txt, control)
    }

    pub(super) fn set_weekday(&mut self, txt: &str) {
        self.weekday = txt.to_string();
    }

    pub(super) fn set_weekend(&mut self, txt: &str) {
        self.weekend = txt.to_string();
    }

    pub(super) fn set_diagram_title(&mut self, txt: &str) {
        self.diagram_title = txt.to_string();
    }

    #[cfg(feature = "presentation")]
    pub(super) fn set_display_mode(&mut self, txt: &str) {
        self.display_mode = txt.to_string();
    }

    pub(super) fn set_acc_title(&mut self, txt: &str) {
        self.acc_title = txt.to_string();
    }

    pub(super) fn set_acc_descr(&mut self, txt: &str) {
        self.acc_descr = txt.to_string();
    }

    pub(super) fn add_section(&mut self, txt: &str) {
        self.current_section = txt.to_string();
        self.current_section_index = Some(self.sections.len());
        self.sections.push(txt.to_string());
    }

    pub(super) fn find_task_by_id(&self, id: &str) -> Option<&RawTask> {
        // Mermaid's upstream ganttDb uses a plain JS object (`taskDb`) for id → index mapping,
        // which makes `__proto__` non-addressable via `taskDb[id]` (prototype mutation). Mirror
        // that observable behavior for parity.
        if id == "__proto__" {
            return None;
        }
        let pos = self.task_index.get(id).copied()?;
        self.raw_tasks.get(pos)
    }

    pub(super) fn find_task_by_id_mut(&mut self, id: &str) -> Option<&mut RawTask> {
        if id == "__proto__" {
            return None;
        }
        let pos = self.task_index.get(id).copied()?;
        self.raw_tasks.get_mut(pos)
    }

    pub(super) fn set_class(&mut self, ids: &str, class_name: &str) {
        for id in ids.split(',') {
            let Some(task) = self.find_task_by_id_mut(id) else {
                continue;
            };
            task.classes.push(class_name.to_string());
        }
    }

    pub(super) fn set_link(
        &mut self,
        ids: &str,
        link_str: &str,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        let link_str = if self.security_level == "loose" {
            link_str.to_owned()
        } else {
            let sanitized = merman_markup::url::sanitize_url_with_checkpoints(link_str, || {
                control.checkpoint()
            })?;
            if self.security_level == "stricter"
                && !merman_markup::url::is_relative_navigation_url(&sanitized)
            {
                return Ok(());
            }
            sanitized
        };
        for id in ids.split(',') {
            if self.find_task_by_id(id).is_some() {
                self.links.insert(id.to_string(), link_str.clone());
            }
        }
        self.set_class(ids, "clickable");
        Ok(())
    }

    pub(super) fn set_click_event(
        &mut self,
        ids: &str,
        function_name: &str,
        function_args: Option<&str>,
    ) {
        if self.security_level == "loose" {
            for id in ids.split(',') {
                if self.find_task_by_id(id).is_some() {
                    let args = parse_callback_args(function_args).unwrap_or_default();
                    let args = if args.is_empty() {
                        vec![id.to_string()]
                    } else {
                        args
                    };
                    self.click_events.insert(
                        id.to_string(),
                        GanttClickEvent {
                            function_name: function_name.to_string(),
                            function_args: args,
                            raw_function_args: function_args.map(|s| s.to_string()),
                        },
                    );
                }
            }
        }
        self.set_class(ids, "clickable");
    }

    pub(super) fn parse_task_info(
        &mut self,
        fields: &[&str],
        control: &OperationControl,
    ) -> OperationControlResult<TaskInfo> {
        parse_task_data(&mut self.task_cnt, fields, control)
    }

    pub(super) fn add_task(&mut self, descr: &str, data: &str, task_info: TaskInfo) {
        let prev_task_id = self.last_task_id.clone();
        let order = if task_info.vert {
            -1
        } else {
            let order = self.last_order;
            self.last_order += 1;
            order
        };

        let raw_task = RawTask {
            section: self.current_section.clone(),
            section_index: self.current_section_index,
            type_: self.current_section.clone(),
            processed: false,
            manual_end_time: false,
            render_end_time: None,
            raw: RawTaskRaw {
                data: data.to_string(),
                start_time: task_info.start_time,
                end_data: task_info.end_data,
            },
            task: descr.to_string(),
            classes: Vec::new(),
            id: task_info.id.clone(),
            prev_task_id,
            active: task_info.active,
            done: task_info.done,
            crit: task_info.crit,
            milestone: task_info.milestone,
            vert: task_info.vert,
            order,
            start_time: None,
            end_time: None,
        };

        let pos = self.raw_tasks.len();
        self.raw_tasks.push(raw_task);
        self.last_task_id = Some(task_info.id.clone());
        self.task_index.insert(task_info.id, pos);
    }

    fn compile_tasks_controlled<'format>(
        &mut self,
        format: &'format DayjsFormat,
        dates: &mut Option<GanttDateIndex<'format>>,
        runtime: &OperationContext,
        work: &mut GanttDateWork<'_>,
    ) -> std::result::Result<bool, GanttTaskError> {
        let mut all_processed = true;
        for i in 0..self.raw_tasks.len() {
            if i % 128 == 0 {
                work.control.checkpoint()?;
            }
            let processed = self.compile_task(i, format, dates, runtime, work)?;
            all_processed = all_processed && processed;
        }
        Ok(all_processed)
    }

    fn compile_task<'format>(
        &mut self,
        pos: usize,
        format: &'format DayjsFormat,
        dates: &mut Option<GanttDateIndex<'format>>,
        runtime: &OperationContext,
        work: &mut GanttDateWork<'_>,
    ) -> std::result::Result<bool, GanttTaskError> {
        let start_spec = self.raw_tasks.get(pos).map(|t| t.raw.start_time.clone());
        let Some(start_spec) = start_spec else {
            return Ok(false);
        };

        match start_spec {
            StartTimeRaw::PrevTaskEnd => {
                let prev_id = self.raw_tasks[pos].prev_task_id.clone();
                if let Some(prev_id) = prev_id
                    && let Some(prev_task) = self.find_task_by_id(&prev_id)
                {
                    self.raw_tasks[pos].start_time = prev_task.end_time;
                }
            }
            StartTimeRaw::GetStartDate { start_data } => {
                let start_time = get_start_date(self, format, &start_data, runtime, work.control)?;
                if let Some(start_time) = start_time {
                    self.raw_tasks[pos].start_time = Some(start_time);
                }
            }
        }

        let Some(start_time) = self.raw_tasks[pos].start_time else {
            return Ok(false);
        };

        let end_data = self.raw_tasks[pos].raw.end_data.clone();
        let end_time = get_end_date(
            self,
            start_time,
            format,
            &end_data,
            self.inclusive_end_dates,
            runtime,
            work.control,
        )?;
        self.raw_tasks[pos].end_time = end_time;
        self.raw_tasks[pos].processed = self.raw_tasks[pos].end_time.is_some();

        if self.raw_tasks[pos].processed {
            self.raw_tasks[pos].manual_end_time = is_strict_yyyy_mm_dd(&end_data);
            self.check_task_dates(pos, format, dates, runtime, work)?;
        }

        Ok(self.raw_tasks[pos].processed)
    }

    fn check_task_dates<'format>(
        &mut self,
        pos: usize,
        format: &'format DayjsFormat,
        dates: &mut Option<GanttDateIndex<'format>>,
        runtime: &OperationContext,
        work: &mut GanttDateWork<'_>,
    ) -> std::result::Result<(), GanttTaskError> {
        if self.excludes.is_empty() || self.raw_tasks[pos].manual_end_time {
            return Ok(());
        }
        let Some(start_time) = self.raw_tasks[pos].start_time else {
            return Ok(());
        };
        let Some(end_time) = self.raw_tasks[pos].end_time else {
            return Ok(());
        };

        let Some(start_time) = add_days_local(start_time, 1, runtime) else {
            return Ok(());
        };
        if start_time > end_time {
            self.raw_tasks[pos].render_end_time = None;
            return Ok(());
        }
        let dates = match dates {
            Some(dates) => dates,
            None => dates.insert(GanttDateIndex::new(self, format, work.control)?),
        };
        let (fixed_end_time, render_end_time) =
            fix_task_dates(dates, start_time, end_time, runtime, work)?;
        self.raw_tasks[pos].end_time = Some(fixed_end_time);
        self.raw_tasks[pos].render_end_time = render_end_time;

        Ok(())
    }

    pub(super) fn finalize_tasks_controlled(
        &mut self,
        runtime: &OperationContext,
        control: &OperationControl,
    ) -> std::result::Result<DayjsFormat, GanttTaskError> {
        control.terminal_checkpoint_at(OperationPhase::Parse)?;
        let format = DayjsFormat::compile(
            if self.raw_tasks.is_empty() {
                ""
            } else {
                &self.date_format
            },
            control,
        )?;
        let mut dates = None;
        let mut work = GanttDateWork { control, steps: 0 };
        let mut all = self.compile_tasks_controlled(&format, &mut dates, runtime, &mut work)?;
        let max_depth = 10;
        let mut iters = 0;
        while !all && iters < max_depth {
            control.checkpoint()?;
            all = self.compile_tasks_controlled(&format, &mut dates, runtime, &mut work)?;
            iters += 1;
        }
        control.checkpoint()?;
        Ok(format)
    }

    pub(super) fn take_tasks(&mut self) -> Vec<RawTask> {
        std::mem::take(&mut self.raw_tasks)
    }
}

fn parse_callback_args(raw: Option<&str>) -> Option<Vec<String>> {
    let raw = raw?;
    let mut out: Vec<String> = Vec::new();

    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in raw.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            ',' if !in_quotes => {
                out.push(cur);
                cur = String::new();
            }
            _ => cur.push(ch),
        }
    }
    out.push(cur);

    let out: Vec<String> = out
        .into_iter()
        .map(|s| {
            let mut item = s.trim_matches(is_ecmascript_whitespace).to_string();
            if item.starts_with('"') && item.ends_with('"') && item.len() >= 2 {
                item = item[1..item.len() - 1].to_string();
            }
            item
        })
        .collect();

    Some(out)
}

#[derive(Debug, Clone)]
pub(super) struct TaskInfo {
    id: String,
    start_time: StartTimeRaw,
    end_data: String,
    active: bool,
    done: bool,
    crit: bool,
    milestone: bool,
    vert: bool,
}

fn merge_list_lower(
    existing: &mut Vec<String>,
    keys: &mut HashSet<String>,
    txt: &str,
    control: &OperationControl,
) -> OperationControlResult<()> {
    control.checkpoint()?;
    let lower = txt.to_lowercase();
    for (index, token) in lower
        .split(|ch| is_ecmascript_whitespace(ch) || ch == ',')
        .enumerate()
    {
        if index.is_multiple_of(128) {
            control.checkpoint()?;
        }
        if !token.is_empty() && !keys.contains(token) {
            let token = token.to_owned();
            keys.insert(token.clone());
            existing.push(token);
        }
    }
    Ok(())
}

fn parse_task_data(
    task_cnt: &mut i64,
    fields: &[&str],
    control: &OperationControl,
) -> OperationControlResult<TaskInfo> {
    let mut active = false;
    let mut done = false;
    let mut crit = false;
    let mut milestone = false;
    let mut vert = false;

    let mut offset = 0;
    for (index, field) in fields.iter().enumerate() {
        if index.is_multiple_of(128) {
            control.checkpoint()?;
        }
        match field.trim_matches(is_ecmascript_whitespace) {
            "active" => active = true,
            "done" => done = true,
            "crit" => crit = true,
            "milestone" => milestone = true,
            "vert" => vert = true,
            _ => break,
        }
        offset += 1;
    }

    let mut next_id = || {
        *task_cnt += 1;
        format!("task{}", *task_cnt)
    };

    let retain = |value: &str| value.trim_matches(is_ecmascript_whitespace).to_owned();
    Ok(match &fields[offset..] {
        [end] => TaskInfo {
            id: next_id(),
            start_time: StartTimeRaw::PrevTaskEnd,
            end_data: retain(end),
            active,
            done,
            crit,
            milestone,
            vert,
        },
        [start, end] => TaskInfo {
            id: next_id(),
            start_time: StartTimeRaw::GetStartDate {
                start_data: retain(start),
            },
            end_data: retain(end),
            active,
            done,
            crit,
            milestone,
            vert,
        },
        [id, start, end] => TaskInfo {
            id: retain(id),
            start_time: StartTimeRaw::GetStartDate {
                start_data: retain(start),
            },
            end_data: retain(end),
            active,
            done,
            crit,
            milestone,
            vert,
        },
        _ => TaskInfo {
            id: next_id(),
            start_time: StartTimeRaw::PrevTaskEnd,
            end_data: String::new(),
            active,
            done,
            crit,
            milestone,
            vert,
        },
    })
}
