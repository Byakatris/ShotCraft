use std::collections::VecDeque;

use egui::Vec2;

use super::Annotation;

pub const MAX_UNDO_STEPS: usize = 50;

#[derive(Debug, Clone)]
pub enum AnnotationCommand {
    Push {
        ann: Option<Annotation>,
        prev_step: u32,
        next_step: u32,
    },
    Remove {
        idx: usize,
        ann: Option<Annotation>,
    },
    Replace {
        idx: usize,
        swapped: Annotation,
    },
    TranslateAll {
        delta: Vec2,
    },
}

impl AnnotationCommand {
    fn earliest_affected_idx(&self, annotations_len: usize) -> usize {
        match self {
            Self::Push { .. } => annotations_len,
            Self::Remove { idx, .. } | Self::Replace { idx, .. } => *idx,
            Self::TranslateAll { .. } => 0,
        }
    }

    fn apply(&mut self, annotations: &mut Vec<Annotation>, step_counter: &mut u32) {
        match self {
            Self::Push { ann, next_step, .. } => {
                if let Some(a) = ann.take() {
                    annotations.push(a);
                }
                *step_counter = *next_step;
            }
            Self::Remove { idx, ann } => {
                if *idx < annotations.len() {
                    *ann = Some(annotations.remove(*idx));
                }
            }
            Self::Replace { idx, swapped } => {
                if let Some(slot) = annotations.get_mut(*idx) {
                    std::mem::swap(slot, swapped);
                }
            }
            Self::TranslateAll { delta } => {
                for ann in annotations {
                    ann.translate(*delta);
                }
            }
        }
    }

    fn revert(&mut self, annotations: &mut Vec<Annotation>, step_counter: &mut u32) {
        match self {
            Self::Push { ann, prev_step, .. } => {
                *ann = annotations.pop();
                *step_counter = *prev_step;
            }
            Self::Remove { idx, ann } => {
                if let Some(a) = ann.take() {
                    let at = (*idx).min(annotations.len());
                    annotations.insert(at, a);
                }
            }
            Self::Replace { idx, swapped } => {
                if let Some(slot) = annotations.get_mut(*idx) {
                    std::mem::swap(slot, swapped);
                }
            }
            Self::TranslateAll { delta } => {
                for ann in annotations {
                    ann.translate(-*delta);
                }
            }
        }
    }
}

pub struct UndoHistory {
    undo_stack: VecDeque<AnnotationCommand>,
    redo_stack: Vec<AnnotationCommand>,
}

impl UndoHistory {
    pub fn new() -> Self {
        Self {
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn push_cmd(&mut self, cmd: AnnotationCommand) {
        self.undo_stack.push_back(cmd);
        while self.undo_stack.len() > MAX_UNDO_STEPS {
            self.undo_stack.pop_front();
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self, annotations: &mut Vec<Annotation>, step_counter: &mut u32) -> Option<usize> {
        let mut cmd = self.undo_stack.pop_back()?;
        cmd.revert(annotations, step_counter);
        let affected = cmd.earliest_affected_idx(annotations.len());
        self.redo_stack.push(cmd);
        Some(affected)
    }

    pub fn redo(&mut self, annotations: &mut Vec<Annotation>, step_counter: &mut u32) -> Option<usize> {
        let mut cmd = self.redo_stack.pop()?;
        let affected = cmd.earliest_affected_idx(annotations.len());
        cmd.apply(annotations, step_counter);
        self.undo_stack.push_back(cmd);
        Some(affected)
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.undo_stack.len()
    }

    #[cfg(test)]
    pub fn is_redo_empty(&self) -> bool {
        self.redo_stack.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use egui::{Color32, Pos2};

    use super::*;

    fn sample_line(x: f32) -> Annotation {
        Annotation::Line {
            start: Pos2::new(x, 0.0),
            end: Pos2::new(x + 20.0, 20.0),
            color: Color32::RED,
            thickness: 3.0,
            dashed: false,
        }
    }

    #[test]
    fn command_history_roundtrips_push_replace_remove_translate_and_batch() {
        let mut h = UndoHistory::new();
        let mut anns = Vec::new();
        let prev_step = 1u32;

        let step_ann = Annotation::Step {
            pos: Pos2::new(10.0, 10.0),
            number: 1,
            color: Color32::WHITE,
            radius: 12.0,
        };
        anns.push(step_ann);
        let mut step = 2u32;
        h.push_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step,
            next_step: 2,
        });

        let line1 = sample_line(10.0);
        let line2 = sample_line(40.0);
        anns.push(line1.clone());
        h.push_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step: 2,
            next_step: 2,
        });

        anns[1] = line2;
        h.push_cmd(AnnotationCommand::Replace {
            idx: 1,
            swapped: line1,
        });

        for a in &mut anns {
            a.translate(Vec2::new(5.0, -3.0));
        }
        h.push_cmd(AnnotationCommand::TranslateAll {
            delta: Vec2::new(5.0, -3.0),
        });

        let removed = anns.remove(0);
        h.push_cmd(AnnotationCommand::Remove {
            idx: 0,
            ann: Some(removed),
        });
        assert_eq!(anns.len(), 1);

        // Undo remove -> 2 items
        assert_eq!(h.undo(&mut anns, &mut step), Some(0));
        assert_eq!(anns.len(), 2);
        // Undo translate -> back to line2 at x=40
        assert_eq!(h.undo(&mut anns, &mut step), Some(0));
        match &anns[1] {
            Annotation::Line { start, .. } => assert!((start.x - 40.0).abs() < 1e-4),
            _ => unreachable!(),
        }
        // Undo replace -> back to line1 at x=10
        assert_eq!(h.undo(&mut anns, &mut step), Some(1));
        match &anns[1] {
            Annotation::Line { start, .. } => assert!((start.x - 10.0).abs() < 1e-4),
            _ => unreachable!(),
        }
        // Redo replace + translate + remove
        assert_eq!(h.redo(&mut anns, &mut step), Some(1));
        assert_eq!(h.redo(&mut anns, &mut step), Some(0));
        assert_eq!(h.redo(&mut anns, &mut step), Some(0));
        assert_eq!(anns.len(), 1);
    }

    #[test]
    fn command_history_enforces_cap_and_clears_redo_on_new_push() {
        let mut h = UndoHistory::new();
        let mut anns = Vec::new();
        let mut step = 1u32;
        for i in 0..(MAX_UNDO_STEPS + 15) {
            let a = sample_line(i as f32);
            anns.push(a);
            h.push_cmd(AnnotationCommand::Push {
                ann: None,
                prev_step: 1,
                next_step: 1,
            });
        }
        assert_eq!(h.len(), MAX_UNDO_STEPS);
        assert!(h.undo(&mut anns, &mut step).is_some());
        assert!(!h.is_redo_empty());
        let a = sample_line(999.0);
        anns.push(a);
        h.push_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step: 1,
            next_step: 1,
        });
        assert!(h.is_redo_empty());
    }
}
