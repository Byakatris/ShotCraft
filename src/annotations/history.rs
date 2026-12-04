use egui::Vec2;

use super::Annotation;

pub const MAX_UNDO_STEPS: usize = 50;

#[derive(Debug, Clone)]
pub enum AnnotationCommand {
    Push {
        ann: Annotation,
        prev_step: u32,
        next_step: u32,
    },
    Remove {
        idx: usize,
        ann: Annotation,
    },
    Replace {
        idx: usize,
        old: Annotation,
        new: Annotation,
    },
    TranslateAll {
        delta: Vec2,
    },
    #[allow(dead_code)]
    Batch(Vec<AnnotationCommand>),
}

impl AnnotationCommand {
    fn apply(&self, annotations: &mut Vec<Annotation>, step_counter: &mut u32) {
        match self {
            Self::Push { ann, next_step, .. } => {
                annotations.push(ann.clone());
                *step_counter = *next_step;
            }
            Self::Remove { idx, .. } => {
                if *idx < annotations.len() {
                    annotations.remove(*idx);
                }
            }
            Self::Replace { idx, new, .. } => {
                if let Some(slot) = annotations.get_mut(*idx) {
                    *slot = new.clone();
                }
            }
            Self::TranslateAll { delta } => {
                for ann in annotations {
                    ann.translate(*delta);
                }
            }
            Self::Batch(cmds) => {
                for cmd in cmds {
                    cmd.apply(annotations, step_counter);
                }
            }
        }
    }

    fn revert(&self, annotations: &mut Vec<Annotation>, step_counter: &mut u32) {
        match self {
            Self::Push { prev_step, .. } => {
                annotations.pop();
                *step_counter = *prev_step;
            }
            Self::Remove { idx, ann } => {
                let at = (*idx).min(annotations.len());
                annotations.insert(at, ann.clone());
            }
            Self::Replace { idx, old, .. } => {
                if let Some(slot) = annotations.get_mut(*idx) {
                    *slot = old.clone();
                }
            }
            Self::TranslateAll { delta } => {
                for ann in annotations {
                    ann.translate(-*delta);
                }
            }
            Self::Batch(cmds) => {
                for cmd in cmds.iter().rev() {
                    cmd.revert(annotations, step_counter);
                }
            }
        }
    }
}

pub struct UndoHistory {
    undo_stack: Vec<AnnotationCommand>,
    redo_stack: Vec<AnnotationCommand>,
}

impl UndoHistory {
    pub fn new() -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn push_cmd(&mut self, cmd: AnnotationCommand) {
        self.undo_stack.push(cmd);
        if self.undo_stack.len() > MAX_UNDO_STEPS {
            let overflow = self.undo_stack.len() - MAX_UNDO_STEPS;
            self.undo_stack.drain(0..overflow);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self, annotations: &mut Vec<Annotation>, step_counter: &mut u32) -> bool {
        let Some(cmd) = self.undo_stack.pop() else {
            return false;
        };
        cmd.revert(annotations, step_counter);
        self.redo_stack.push(cmd);
        true
    }

    pub fn redo(&mut self, annotations: &mut Vec<Annotation>, step_counter: &mut u32) -> bool {
        let Some(cmd) = self.redo_stack.pop() else {
            return false;
        };
        cmd.apply(annotations, step_counter);
        self.undo_stack.push(cmd);
        true
    }

    #[allow(dead_code)]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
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
        anns.push(step_ann.clone());
        let mut step = 2u32;
        h.push_cmd(AnnotationCommand::Push {
            ann: step_ann.clone(),
            prev_step,
            next_step: 2,
        });

        let line1 = sample_line(10.0);
        let line2 = sample_line(40.0);
        anns.push(line1.clone());
        h.push_cmd(AnnotationCommand::Push {
            ann: line1.clone(),
            prev_step: 2,
            next_step: 2,
        });

        anns[1] = line2.clone();
        h.push_cmd(AnnotationCommand::Replace {
            idx: 1,
            old: line1.clone(),
            new: line2.clone(),
        });

        for a in &mut anns {
            a.translate(Vec2::new(5.0, -3.0));
        }
        h.push_cmd(AnnotationCommand::TranslateAll {
            delta: Vec2::new(5.0, -3.0),
        });

        let removed = anns.remove(0);
        h.push_cmd(AnnotationCommand::Remove { idx: 0, ann: removed });
        assert_eq!(anns.len(), 1);

        // Undo remove -> 2 items
        assert!(h.undo(&mut anns, &mut step));
        assert_eq!(anns.len(), 2);
        // Undo translate -> back to line2 at x=40
        assert!(h.undo(&mut anns, &mut step));
        match &anns[1] {
            Annotation::Line { start, .. } => assert!((start.x - 40.0).abs() < 1e-4),
            _ => unreachable!(),
        }
        // Undo replace -> back to line1 at x=10
        assert!(h.undo(&mut anns, &mut step));
        match &anns[1] {
            Annotation::Line { start, .. } => assert!((start.x - 10.0).abs() < 1e-4),
            _ => unreachable!(),
        }
        // Redo replace + translate + remove
        assert!(h.redo(&mut anns, &mut step));
        assert!(h.redo(&mut anns, &mut step));
        assert!(h.redo(&mut anns, &mut step));
        assert_eq!(anns.len(), 1);

        // Batch undo/redo
        let batch = AnnotationCommand::Batch(vec![
            AnnotationCommand::TranslateAll {
                delta: Vec2::new(5.0, 0.0),
            },
            AnnotationCommand::Push {
                ann: sample_line(80.0),
                prev_step: step,
                next_step: step + 1,
            },
        ]);
        batch.apply(&mut anns, &mut step);
        h.push_cmd(batch);
        assert_eq!(anns.len(), 2);
        assert_eq!(step, 3);
        assert!(h.undo(&mut anns, &mut step));
        assert_eq!(anns.len(), 1);
        assert_eq!(step, 2);
    }

    #[test]
    fn command_history_enforces_cap_and_clears_redo_on_new_push() {
        let mut h = UndoHistory::new();
        let mut anns = Vec::new();
        let mut step = 1u32;
        for i in 0..(MAX_UNDO_STEPS + 15) {
            let a = sample_line(i as f32);
            anns.push(a.clone());
            h.push_cmd(AnnotationCommand::Push {
                ann: a,
                prev_step: 1,
                next_step: 1,
            });
        }
        assert_eq!(h.len(), MAX_UNDO_STEPS);
        assert!(h.undo(&mut anns, &mut step));
        assert!(!h.is_redo_empty());
        let a = sample_line(999.0);
        anns.push(a.clone());
        h.push_cmd(AnnotationCommand::Push {
            ann: a,
            prev_step: 1,
            next_step: 1,
        });
        assert!(h.is_redo_empty());
    }
}
